//! The pickup in a running game, driven on the wheels of the `vehicles` plugin.
use super::tests::Lab;
use engine::error::Args;
use glam::{DQuat, DVec3};
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub(super) struct Seen {
    pub at: DVec3,
    pub turn: DQuat,
}
impl Seen {
    pub fn up(&self) -> f64 {
        (self.turn * DVec3::Y).y
    }
    fn ahead(&self) -> DVec3 {
        self.turn * DVec3::NEG_Z
    }
}
/// Where entities are, from one tick to the last in steps of `every`. Asking
/// for all of it at once plays the run again only once.
pub(super) fn watch(lab: &Lab, run: &str, ids: &[&str], from: u64, every: u64) -> Vec<Vec<Seen>> {
    let probes: Vec<Value> = ids.iter().flat_map(|id| ["translation", "rotation"]
        .map(|field| json!({"name":format!("{id} {field}"),"entity":id,"field":format!("/{field}")}))).collect();
    let told = lab.call("run.measure", json!({"run":run,"from":from,"every":every,"raw":true,"limit":2000,"probes":probes})).unwrap();
    assert!(told["next"].is_null());
    told["rows"].as_array().unwrap().iter().map(|row| ids.iter().map(|id| {
        let read = |field: &str| serde_json::from_value::<Vec<f64>>(row["samples"][format!("{id} {field}")]["value"].clone()).unwrap();
        Seen { at: DVec3::from_slice(&read("translation")), turn: DQuat::from_slice(&read("rotation")) }
    }).collect()).collect()
}
struct Game<'a> {
    lab: &'a Lab,
    run: String,
    tick: u64,
}
impl Game<'_> {
    fn play(&mut self, seconds: f64, input: Value) {
        let id = format!("keys_{}", self.tick);
        // Keys are pressed, or let go when they are not listed.
        let mut held = json!({"moveX":0,"moveY":0,"brake":0,"doors":0});
        held.as_object_mut().unwrap().extend(input.as_object().unwrap().clone());
        self.lab.put("run.input", json!({"run":self.run,"expectedTick":self.tick,"command":{"id":id,"action":"input","input":held}})).unwrap();
        let ticks = (seconds * 60.).round() as u64;
        let mut left = ticks;
        while left > 0 {
            let n = left.min(60);
            let went = self.lab.put("run.step", json!({"run":self.run,"ticks":n,"expectedTick":self.tick})).unwrap();
            assert!(went.get("failure").is_none(), "{went}");
            self.tick += n;
            left -= n;
        }
    }
    fn row(&self, id: &str, fields: &[&str]) -> Value {
        self.lab.call("play.actors", json!({"run":self.run,"id":id,"fields":fields})).unwrap()["rows"][0].clone()
    }
    fn see(&self, id: &str) -> Seen {
        let row = self.row(id, &["translation", "rotation"]);
        let read = |v: &Value| serde_json::from_value::<Vec<f64>>(v.clone()).unwrap();
        Seen { at: DVec3::from_slice(&read(&row["translation"])), turn: DQuat::from_slice(&read(&row["rotation"])) }
    }
}

/// A cart on four wheels. They are listed first, before the body they are on.
const CART: &str = r#"for (const [i, x, z] of [[0, -0.5, -0.8], [1, 0.5, -0.8], [2, -0.5, 0.8], [3, 0.5, 0.8]])
  part(`wheel_${i}`, cylinder({ radius: 0.2, height: 0.1, axis: "x" }).at([x, 0.2, z]), { joint: spin({ axis: "x" }) })
part("body", box(0.8, 0.3, 2).at([0, 0.45, 0]))"#;

fn place(lab: &Lab, source: &str, place: Value) -> Value {
    lab.build(json!({"id":"car","source":source,"views":[],"quality":"draft","place":place})).unwrap()
}
fn script(lab: &Lab, id: &str) -> String {
    lab.project().scripts.get(id).unwrap().clone()
}
fn edit(lab: &Lab, ops: Value) {
    lab.put("scene.patch", json!({"base":lab.head(),"ops":ops})).unwrap();
}
fn binding(lab: &Lab, id: &str) -> Value {
    serde_json::to_value(&lab.project().by_id(id).unwrap().components.driver.as_ref().unwrap().bindings["vehicle"]).unwrap()
}

#[test]
fn a_placed_pickup_drives_steers_and_rests_on_its_wheels() {
    let lab = Lab::new();
    let source = include_str!("../recipes/pickup.psy");
    edit(&lab, json!([{"op":"terrain.configure","value":{"form":"flat"}}]));
    // Placed as a thing that stands first, so its wheels were bodies on joints.
    assert_eq!(place(&lab, source, json!({"as":"truck"}))["placed"]["joints"], 10);
    let built = place(&lab, source, json!({"as":"truck","drive":true}));
    println!("{:#}", built["placed"]["drives"]);
    // Two doors and the tailgate are left.
    assert_eq!(built["placed"]["joints"], 3);
    assert_eq!(built["placed"]["drives"]["keys"], json!({"drive":"moveY","steer":"moveX","brake":"Space","doors":"KeyF"}));
    // The player draws every wheel where the wheel is, not where the body is.
    let p = lab.project();
    for part in ["wheel_front_left", "wheel_front_right", "wheel_rear_left", "wheel_rear_right", "steer_left", "steer_right", "steering_wheel"] {
        let id = format!("truck.{part}");
        let anchor = world::visual::placement::Anchor::new(&p, p.by_id(&id).unwrap()).unwrap();
        assert_eq!(anchor.controller, Some(id));
    }
    // Nothing else is needed to play.
    let run = lab.put("run.start", json!({"seat":0})).unwrap().text("run").unwrap().to_owned();
    let mut game = Game { lab: &lab, run, tick: 0 };
    let shut = |game: &Game| {
        let body = game.see("truck").turn;
        ["door_left", "door_right", "tailgate"].map(|d| (body.inverse() * game.see(&format!("truck.{d}")).turn).to_axis_angle().1.to_degrees())
    };

    // It stands as it was modelled, on all four springs.
    game.play(3., json!({}));
    let rest = game.see("truck");
    assert!(rest.at.length() < 0.01 && rest.up() > 0.9999, "{}", rest.at);
    for part in ["wheel_front_left", "wheel_front_right", "wheel_rear_left", "wheel_rear_right"] {
        let wheel = game.see(&format!("truck.{part}"));
        assert!((wheel.at.y - 0.39).abs() < 0.01, "{part} {}", wheel.at);
    }

    game.play(4., json!({"moveY":1}));
    let fast = game.see("truck");
    assert!(fast.at.z < -30. && fast.at.x.abs() < 0.5 && fast.up() > 0.99, "{}", fast.at);
    // The wheels came along, and each touches the ground below it.
    let wheel = game.see("truck.wheel_rear_left");
    assert!((wheel.at - fast.at).length() < 1.7 && (wheel.at.y - 0.39).abs() < 0.05, "{}", wheel.at);
    // A wheel that rolls forward turns its top forward, by what it covered.
    let (before, at) = (wheel.turn, wheel.at);
    game.play(1. / 60., json!({"moveY":1}));
    let wheel = game.see("truck.wheel_rear_left");
    let (axis, angle) = (wheel.turn * before.inverse()).to_axis_angle();
    assert!(axis.x < -0.99 && (angle * 0.39 - (wheel.at - at).length()).abs() < 0.02, "{axis} {angle} {}", (wheel.at - at).length());

    // At full speed it bends without lifting a wheel.
    game.play(1.5, json!({"moveY":1,"moveX":1}));
    let quick = game.see("truck");
    assert!(quick.ahead().x > 0.2 && quick.up() > 0.99, "{} {}", quick.ahead(), quick.up());
    game.play(1.8, json!({"brake":0.8}));
    game.play(2., json!({"moveY":0.4,"moveX":1}));
    let turned = game.see("truck");
    println!("right turn: at {} way {} doors {:?}", turned.at, turned.ahead(), shut(&game));
    assert!(turned.ahead().x > 0.7 && turned.up() > 0.97, "{}", turned.ahead());
    // The front wheels point into the bend, further than the body, and the
    // driver's wheel is turned clockwise as the driver sees it.
    let front = game.see("truck.steer_left").turn * DVec3::NEG_Z;
    assert!(front.cross(turned.ahead()).y > 0.05, "{front}");
    let (axis, angle) = (turned.turn.inverse() * game.see("truck.steering_wheel").turn).to_axis_angle();
    assert!(axis.z < -0.5 && angle > 0.3, "{axis} {angle}");
    game.play(5., json!({"brake":1}));
    let still = game.see("truck");
    println!("stopped: at {} doors {:?}", still.at, shut(&game));
    assert!(still.up() > 0.999 && still.at.y.abs() < 0.02);
    assert!(shut(&game).iter().all(|a| *a < 3.), "{:?}", shut(&game));

    // A key opens the doors and closes them, and the car stays where it is.
    game.play(3., json!({"brake":1,"doors":1}));
    let open = shut(&game);
    println!("open {open:?}");
    assert!((open[0] - 65.).abs() < 4. && (open[1] - 65.).abs() < 4. && open[2] < 3., "{open:?}");
    game.play(0.1, json!({"brake":1}));
    game.play(3., json!({"brake":1,"doors":1}));
    assert!(shut(&game).iter().all(|a| *a < 3.), "{:?}", shut(&game));
    assert!(game.see("truck").at.distance(still.at) < 0.3);
}

#[test]
fn only_a_model_with_wheels_can_drive() {
    let lab = Lab::new();
    let e = lab.build(json!({"id":"crate","source":"part(\"crate\", box(1, 1, 1).on([0, 0, 0]))","views":[],"place":{"drive":true}})).unwrap_err();
    assert!(format!("{e:#}").contains("has 0") && format!("{e:#}").contains("spin({ axis"), "{e:#}");
}

#[test]
fn a_model_can_go_from_wheels_to_standing_and_back() {
    let lab = Lab::new();
    let joints = |want: Value| place(&lab, CART, want)["placed"]["joints"].clone();
    let parent = || lab.project().by_id("cart.wheel_0").unwrap().parent.clone();
    assert_eq!(joints(json!({"as":"cart","drive":true})), 0);
    assert_eq!(parent().as_deref(), Some("cart"));
    // It goes on driving until it is told not to.
    let head = lab.project();
    assert_eq!(joints(json!({"as":"cart"})), 0);
    assert_eq!(serde_json::to_value(&lab.project().scene).unwrap(), serde_json::to_value(&head.scene).unwrap());
    assert_eq!(serde_json::to_value(&lab.project().game).unwrap(), serde_json::to_value(&head.game).unwrap());
    assert_eq!(joints(json!({"as":"cart","drive":false})), 4);
    assert_eq!(parent(), None);
    for id in ["cart", "cart.wheel_0"] {
        let p = lab.project();
        let parts = &p.by_id(id).unwrap().components;
        assert!(parts.driver.is_none() && parts.plugin_data.is_empty(), "{id}");
    }
    assert_eq!(joints(json!({"as":"cart","drive":true})), 0);
    assert_eq!(parent().as_deref(), Some("cart"));
}

#[test]
fn placing_again_brings_new_numbers_and_keeps_what_was_edited() {
    let lab = Lab::new();
    let want = json!({"as":"cart","drive":true});
    place(&lab, CART, want.clone());
    let fitted = || lab.project().by_id("cart").unwrap().components.plugin_data["vehicles.Vehicle"].clone();
    let radius = || fitted()["mounts"][0][3].as_f64().unwrap();
    assert!((radius() - 0.2).abs() < 1e-6);
    let mut own = binding(&lab, "cart");
    own["params"]["tune"]["power"] = json!(2);
    let (vehicle, game) = (script(&lab, "vehicle").replace("1.8 : -1.8", "3 : -3"), script(&lab, "game").replace("the camera behind", "a camera near"));
    let mut data = json!(lab.project().by_id("cart").unwrap().components.plugin_data);
    data["vehicles.Vehicle"]["stability"] = json!(0.25);
    edit(&lab, json!([
        {"op":"component.set","entity":"cart","component":"PluginData","value":data},
        {"op":"set","entity":"cart","component":"Driver","field":"bindings","value":{"vehicle":own}},
        {"op":"script.set","id":"vehicle","source":vehicle}, {"op":"script.set","id":"game","source":game}]));
    let bigger = CART.replace("radius: 0.2", "radius: 0.22").replace("0.2, z", "0.22, z");
    let told = place(&lab, &bigger, want);
    assert!((radius() - 0.22).abs() < 1e-6);
    assert_eq!(fitted()["stability"], 0.25);
    assert_eq!(binding(&lab, "cart")["params"]["tune"]["power"], 2);
    assert_eq!((script(&lab, "vehicle"), script(&lab, "game")), (vehicle, game));
    assert!(told["notices"].to_string().contains("`vehicle` was edited"), "{}", told["notices"]);
}

#[test]
fn chosen_springs_and_speed_stay_when_the_car_is_placed_again() {
    let lab = Lab::new();
    let spring = || lab.project().by_id("cart").unwrap().components.plugin_data["vehicles.Vehicle"]["struts"][0][2].as_f64().unwrap();
    let tune = |field: &str| binding(&lab, "cart")["params"]["tune"][field].as_f64().unwrap();
    place(&lab, CART, json!({"as":"cart","drive":true}));
    let soft = spring();
    place(&lab, CART, json!({"as":"cart","drive":{"bounce":4.8,"top":4}}));
    // Three times as often in a second takes nine times the stiffness.
    assert!((spring() / soft - 9.).abs() < 0.1, "{} after {soft}", spring());
    assert_eq!((tune("bounce"), tune("top")), (4.8, 4.));
    let stiff = spring();
    for again in [json!({"as":"cart"}), json!({"as":"cart","drive":true})] {
        place(&lab, CART, again);
        assert_eq!((spring(), tune("bounce"), tune("top")), (stiff, 4.8, 4.));
    }
    // Typed by hand it counts from the next placing on.
    let mut own = binding(&lab, "cart");
    own["params"]["tune"]["bounce"] = json!(1.6);
    edit(&lab, json!([{"op":"set","entity":"cart","component":"Driver","field":"bindings","value":{"vehicle":own}}]));
    assert_eq!(spring(), stiff);
    place(&lab, CART, json!({"as":"cart"}));
    assert_eq!(spring(), soft);
    for (wrong, told) in [(json!({"bouncy":3}), "bounce"), (json!("fast"), "place.drive")] {
        let e = lab.build(json!({"id":"car","source":CART,"views":[],"quality":"draft","place":{"as":"cart","drive":wrong}})).unwrap_err();
        assert!(format!("{e:?}").contains(told), "{e:?}");
    }
}
#[test]
fn a_game_with_its_own_rules_and_keys_keeps_them() {
    let lab = Lab::new();
    let rules = "function step(f) { return { state: { n: (f.state.n ?? 0) + 1 } } }\nreturn { step }";
    edit(&lab, json!([{"op":"script.set","id":"game","source":rules},
        {"op":"game.set","field":"play.controls","value":{"actions":[{"id":"jump","label":"Jump","key":"Space","button":0}]}}]));
    let told = place(&lab, CART, json!({"as":"cart","drive":true}));
    assert_eq!(script(&lab, "game"), rules);
    assert!(told["notices"].to_string().contains(".follow(f"), "{}", told["notices"]);
    assert_eq!(told["placed"]["drives"]["keys"]["brake"], "KeyB");
    // The line in the notice works as it is.
    let line = told["notices"].as_array().unwrap().iter().find_map(|n| Some(n.as_str()?.split_once("return `")?.1.split_once('`')?.0.to_owned())).unwrap();
    edit(&lab, json!([{"op":"script.set","id":"game","source":format!("function step(f) {{ const {{ camera }} = {{ {line} }}; return {{ state: f.state, camera }} }}\nreturn {{ step }}")}]));
    let run = lab.put("run.start", json!({"seat":0})).unwrap().text("run").unwrap().to_owned();
    let mut game = Game { lab: &lab, run, tick: 0 };
    game.play(2., json!({"moveY":1}));
    assert!(game.see("cart").at.z < -3., "{}", game.see("cart").at);

    // A second one waits, and the first keeps the keys.
    let told = place(&lab, CART, json!({"as":"van","at":[4, 0, 0],"drive":true}));
    assert!(told["notices"].to_string().contains("parked"), "{}", told["notices"]);
    let run = lab.put("run.start", json!({"seat":0})).unwrap().text("run").unwrap().to_owned();
    let mut game = Game { lab: &lab, run, tick: 0 };
    game.play(2., json!({"moveY":1}));
    assert!(game.see("cart").at.z < -3. && game.see("van").at.distance(DVec3::new(4., 0., 0.)) < 0.05, "{}", game.see("van").at);
}

/// One script drives the wheels and turns the cap of the tank.
#[test]
fn a_model_with_wheels_may_have_a_screw() {
    let lab = Lab::new();
    let source = r#"const body = part("body", box(0.8, 0.3, 2).at([0, 0.45, 0]))
for (const [i, x, z] of [[0, -0.5, -0.8], [1, 0.5, -0.8], [2, -0.5, 0.8], [3, 0.5, 0.8]])
  part(`wheel_${i}`, cylinder({ radius: 0.2, height: 0.1, axis: "x" }).at([x, 0.2, z]), { parent: body, joint: spin({ axis: "x" }) })
part("cap", cylinder(0.06, 0.04).at([0, 0.62, 0]), { parent: body, joint: screw({ axis: "y", at: [0, 0.6, 0], pitch: 0.01, limits: [0, 1800] }) })"#;
    lab.put("scene.patch", json!({"base":lab.head(),"ops":[{"op":"terrain.configure","value":{"form":"flat"}}]})).unwrap();
    let built = lab.build(json!({"id":"cart","source":source,"views":[],"quality":"draft","place":{"as":"cart","drive":true}})).unwrap();
    let script = built["placed"]["script"].as_str().unwrap().replace("turnScrews(f, f.state)", "turnScrews(f, f.state, { \"cart.cap\": 12 })");
    lab.put("scene.patch", json!({"base":lab.head(),"ops":[{"op":"script.set","id":"game","source":script}]})).unwrap();
    let run = lab.put("run.start", json!({"seat":0})).unwrap().text("run").unwrap().to_owned();
    let mut game = Game { lab: &lab, run, tick: 0 };
    let height = |game: &Game| {
        let (body, cap) = (game.see("cart"), game.see("cart.cap"));
        (body.turn.inverse() * (cap.at - body.at)).y
    };
    game.play(4., json!({"moveY":1}));
    println!("at {} cap {}", game.see("cart").at, height(&game));
    assert!(game.see("cart").at.z < -10.);
    // Five turns and no more.
    assert!((height(&game) - 0.65).abs() < 0.002, "{}", height(&game));
}

/// How far a car wanders in ten seconds, how far it turns, and how much it
/// shakes from one tick to the next, while nobody touches it.
fn rests(game: &mut Game, id: &str) -> [f64; 3] {
    let from = game.tick;
    game.play(10., json!({}));
    let seen: Vec<Seen> = watch(game.lab, &game.run, &[id], from, 1).into_iter().map(|row| row[0]).collect();
    assert_eq!(seen.len(), 601);
    let shake = seen.windows(2).map(|w| w[0].at.distance(w[1].at)).fold(0., f64::max);
    let (start, end) = (seen[0], seen[600]);
    // The arc cosine of a number this near to 1 is mostly rounding.
    let turned = 2. * (end.turn * start.turn.inverse()).xyz().length().min(1.).asin();
    [end.at.distance(start.at), turned.to_degrees(), shake]
}
fn start(lab: &Lab) -> Game<'_> {
    let run = lab.put("run.start", json!({"seat":0})).unwrap().text("run").unwrap().to_owned();
    Game { lab, run, tick: 0 }
}

#[test]
fn a_car_that_is_left_alone_neither_creeps_nor_shakes() {
    let lab = Lab::new();
    edit(&lab, json!([{"op":"terrain.configure","value":{"form":"flat"}}]));
    place(&lab, include_str!("../recipes/pickup.psy"), json!({"as":"truck","drive":true}));
    let mut game = start(&lab);
    game.play(3., json!({}));
    let [far, turned, shake] = rests(&mut game, "truck");
    println!("flat, never moved: {far:.6} {turned:.6} {shake:.6}");
    assert!(far < 0.001 && turned < 0.05 && shake < 0.0001, "{far} {turned} {shake}");
    // The same after a drive, once it has rolled to a stop.
    game.play(1., json!({"moveY":1,"moveX":-0.5}));
    game.play(3., json!({"brake":1}));
    let [far, turned, shake] = rests(&mut game, "truck");
    println!("flat, after a drive: {far:.6} {turned:.6} {shake:.6}");
    assert!(far < 0.001 && turned < 0.05 && shake < 0.0001, "{far} {turned} {shake}");
}

/// Ground that rises evenly toward +Z, 22 cm a metre.
pub(super) fn hill() -> Value {
    let cm: Vec<i32> = (0..17 * 17).map(|k| (k / 17 - 8) * 175).collect();
    json!({"op":"terrain.configure","value":{"form":"flat","field":{"origin":[-64, -64],"spacing":8,"columns":17,"rows":17,"cm":cm}}})
}

#[test]
fn a_car_stands_on_a_hill_as_steep_as_the_hill_and_stays_there() {
    let lab = Lab::new();
    edit(&lab, json!([hill()]));
    let source = include_str!("../recipes/pickup.psy");
    for (turn, steep) in [(0, DVec3::Z), (90, DVec3::X)] {
        place(&lab, source, json!({"as":"truck","at":[0, 0, 0],"turn":turn,"drive":true}));
        let mut game = start(&lab);
        let first = game.see("truck");
        let lean = first.turn.inverse() * DVec3::new(0., 0.21875, 1.).normalize();
        assert!(lean.y.abs() < 0.01 && lean.dot(steep).abs() > 0.99, "{lean}");
        game.play(3., json!({}));
        let settled = game.see("truck");
        assert!(settled.at.distance(first.at) < 0.15, "{} {}", first.at, settled.at);
        let [far, turned, shake] = rests(&mut game, "truck");
        println!("hill, turned {turn}: {far:.6} {turned:.6} {shake:.6}");
        assert!(far < 0.002 && turned < 0.1 && shake < 0.0002, "{far} {turned} {shake}");
    }
}

#[test]
fn another_behavior_can_drive_a_car_that_the_player_does_not() {
    let lab = Lab::new();
    place(&lab, CART, json!({"as":"cart","drive":true}));
    let mut own = binding(&lab, "cart");
    own["params"]["tune"]["player"] = json!(false);
    edit(&lab, json!([{"op":"set","entity":"cart","component":"Driver","field":"bindings","value":{"vehicle":own,"pilot":{"module":"pilot"}}},
        {"op":"game.set","field":"play.sdk.behaviors.pilot","value":{"script":"pilot","plugins":["vehicles"]}},
        {"op":"script.set","id":"pilot","source":"return { onTick(c) { c.plugin(\"vehicles\").drive(\"go\", { target: c.id, throttle: 0.3, park: 0 }) } }"}]));
    let mut game = start(&lab);
    game.play(3., json!({"moveY":-1}));
    assert!(game.see("cart").at.z < -5., "{}", game.see("cart").at);
}

#[test]
fn of_two_cars_only_the_players_drives_and_a_swap_swaps_them() {
    let lab = Lab::new();
    edit(&lab, json!([{"op":"terrain.configure","value":{"form":"flat"}}]));
    place(&lab, CART, json!({"as":"one","drive":true}));
    place(&lab, CART, json!({"as":"two","at":[4, 0, 0],"drive":true}));
    // Placed again, each is still what it was.
    place(&lab, &CART.replace("box(0.8, 0.3, 2)", "box(0.8, 0.32, 2)"), json!({"as":"one"}));
    place(&lab, &CART.replace("box(0.8, 0.3, 2)", "box(0.8, 0.32, 2)"), json!({"as":"two"}));
    let far = |lab: &Lab| {
        let mut game = start(lab);
        game.play(2., json!({"moveY":1}));
        ["one", "two"].map(|id| -game.see(id).at.z)
    };
    let [one, two] = far(&lab);
    assert!(one > 3. && two.abs() < 0.05, "{one} {two}");
    for (id, player) in [("one", false), ("two", true)] {
        let mut own = binding(&lab, id);
        own["params"]["tune"]["player"] = json!(player);
        edit(&lab, json!([{"op":"set","entity":id,"component":"Driver","field":"bindings","value":{"vehicle":own}}]));
    }
    let [one, two] = far(&lab);
    assert!(two > 3. && one.abs() < 0.05, "{one} {two}");
}

/// A machine with a heavy carriage in front, on a slider, that steers with the
/// wheels behind.
const LIFTER: &str = r#"const body = part("body", box(0.8, 0.7, 1.7).at([0, 0.7, 0.2]), { mass: 1900 })
for (const [side, x] of [["left", -0.5], ["right", 0.5]]) {
  const wheel = (z) => cylinder({ radius: 0.3, height: 0.16, axis: "x" }).at([x, 0.3, z])
  part(`front_${side}`, wheel(-0.5), { parent: body, mass: 30, joint: spin({ axis: "x" }) })
  const hub = part(`hub_${side}`, box(0.05, 0.05, 0.05).at([x * 0.8, 0.3, 0.9]), { parent: body, mass: 5, joint: hinge({ axis: "y", at: [x * 0.8, 0.3, 0.9], limits: [-45, 45] }) })
  part(`rear_${side}`, wheel(0.9), { parent: hub, mass: 30, joint: spin({ axis: "x" }) })
}
part("carriage", box(0.8, 0.5, 0.1).at([0, 0.4, -0.95]), { parent: body, mass: 400, joint: slider({ axis: "y", limits: [0, 2] }) })"#;

#[test]
fn a_parked_machine_with_a_heavy_carriage_stands_still() {
    let lab = Lab::new();
    edit(&lab, json!([{"op":"terrain.configure","value":{"form":"flat"}}]));
    let built = place(&lab, LIFTER, json!({"as":"truck","drive":true}));
    println!("{}", built["notices"]);
    let run = lab.put("run.start", json!({"seat":0})).unwrap().text("run").unwrap().to_owned();
    let mut game = Game { lab: &lab, run, tick: 0 };
    let mut seen = vec![];
    for _ in 0..10 {
        game.play(1., json!({}));
        let s = game.see("truck");
        println!("{} s: at {:.4} lean {:.2} degrees", seen.len() + 1, s.at, s.up().clamp(-1., 1.).acos().to_degrees());
        seen.push(s);
    }
    let crept = (seen[9].at - seen[1].at).length();
    assert!(crept < 0.005 && seen[9].up() > 0.99995, "crept {crept} m, up {}", seen[9].up());
}
