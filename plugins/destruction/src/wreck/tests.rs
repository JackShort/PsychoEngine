use super::fall::{Condition, Strike};
use super::*;
use crate::DestructionPlugin;
use crate::sim::DestructionState;
use serde_json::{Value, json};
use world::physics::{BodyKind, PhysicsConfig, Shape};
use world::plugin::{InitCtx, PluginId, PluginRegistry, PluginState, SimPlugin};
use world::{Physics, Presentation, Stage, Terrain};

/// Cubes of `side` metres with walls that make up a tenth of them, as a model that was cut.
fn blocks(n: [i32; 3], side: f32) -> Value {
    let at = |i: i32, j: i32, k: i32| (i + n[0] * (j + n[1] * k)) as usize;
    let (mut parts, mut shells, mut joins) = (vec![], vec![], vec![]);
    let h = side * 0.5;
    for k in 0..n[2] {
        for j in 0..n[1] {
            for i in 0..n[0] {
                let c = Vec3::new(i as f32 - (n[0] - 1) as f32 * 0.5, j as f32 + 0.5, k as f32 - (n[2] - 1) as f32 * 0.5) * side;
                parts.push(json!([c.x, c.y, c.z, h, h, h, side.powi(3) * 0.1, u8::from(j == 0)]));
                let corners: Vec<Vec3> = (0..8).map(|b| c + Vec3::new([-h, h][b & 1], [-h, h][b >> 1 & 1], [-h, h][b >> 2])).collect();
                let shell = hull::around(&corners);
                shells.push(json!([shell.points, shell.triangles]));
                for (a, b, c) in [(1, 0, 0), (0, 1, 0), (0, 0, 1)] {
                    if i + a < n[0] && j + b < n[1] && k + c < n[2] {
                        joins.push(json!([at(i, j, k), at(i + a, j + b, k + c), side * side * 0.2]));
                    }
                }
            }
        }
    }
    json!({"version": 1, "material": "concrete", "matter": [2320, 0.75, 0.12, 0.64], "fit": null, "parts": parts, "shells": shells, "joins": joins,
        "mounds": [[0., 0., 0., side * 1.5, 40.]], "rubble": 0.5})
}

struct Town {
    stage: Stage,
    physics: Physics,
    poses: BTreeMap<String, Presentation>,
    state: Box<dyn PluginState>,
    none: BTreeMap<PluginId, Box<dyn PluginState>>,
    plugins: PluginRegistry,
    tick: u32,
}
impl Town {
    fn new(pieces: Value, at: [f32; 3], traits: Value) -> Self {
        let mut p = world::fixtures::example();
        p.game.terrain = Some(Terrain { form: world::Landform::Flat, water: world::Water::Dry, ..Default::default() });
        p.scene.entities.clear();
        let asset = p.assets.values().next().cloned().unwrap_or_else(|| {
            serde_json::from_value(json!({"source": "assets/a", "digest": "0", "format": "model", "bytes": 1, "license": "own", "author": "own"})).unwrap()
        });
        p.assets.insert("house.broken".into(), world::Asset { settings: json!({"breakable": pieces}), format: "model".into(), ..asset });
        let mut e: Entity = serde_json::from_value(json!({"id": "house", "name": "house", "components": {
            "Transform": {"translation": at, "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]},
            "Visual": {"kind": "model", "asset": "house", "form": "whole", "parts": [{"kind": "model", "asset": "house.broken", "form": "broken"}]},
            "Body": {"kind": "static", "layer": 4, "shape": {"type": "box", "halfExtents": [6, 12, 6]}}
        }}))
        .unwrap();
        let mut c = json!({"model": "house.broken"});
        c.as_object_mut().unwrap().extend(traits.as_object().unwrap().clone());
        e.components.plugin_data.insert("destruction.Breakable".into(), c);
        let mut physics = Physics::new(PhysicsConfig::default()).unwrap();
        physics.insert("house", e.components.body.as_ref().unwrap(), at, [0., 0., 0., 1.]).unwrap();
        p.scene.entities.push(e);
        p.game.plugin_configs.insert("destruction".into(), json!({}));
        assert!(DestructionPlugin.validate_project(&p).is_empty(), "{:?}", DestructionPlugin.validate_project(&p));
        let state = DestructionPlugin.init(&InitCtx { project: &p, config: &json!({}), seed: 7 }).unwrap();
        let poses = [("house".to_owned(), Presentation { translation: at, ..Default::default() })].into();
        Self { stage: Stage::from_project(&p), physics, poses, state, none: Default::default(), plugins: PluginRegistry::new(), tick: 0 }
    }
    fn with<T>(&mut self, f: impl FnOnce(&mut DestructionState, &mut TickCtx<'_>) -> T) -> T {
        let mut ctx = TickCtx {
            tick: self.tick,
            dt: 1. / world::HZ as f32,
            seed: 7,
            stage: &self.stage,
            physics: &mut self.physics,
            poses: &mut self.poses,
            other_states: &self.none,
            registry: &self.plugins,
        };
        f(self.state.as_any_mut().downcast_mut().unwrap(), &mut ctx)
    }
    fn wrecks(&self) -> &Wrecks {
        &self.state.as_any().downcast_ref::<DestructionState>().unwrap().wrecks
    }
    fn strike(&mut self, target: Option<&str>, point: [f32; 3], radius: f32, damage: f32) -> usize {
        let blow = Strike { from: point.into(), to: point.into(), radius, damage, impulse: None, cause: 9 };
        self.with(|s, ctx| s.wrecks.strike(ctx, target, &blow)).len()
    }
    fn step(&mut self, ticks: u32) {
        for _ in 0..ticks {
            self.tick += 1;
            self.with(|s, ctx| s.wrecks.before(ctx, 160)).unwrap();
            self.physics.step(&self.stage.terrain, -100.).unwrap();
            self.with(|s, ctx| s.wrecks.after(ctx)).unwrap();
        }
    }
    fn now(&self) -> Condition {
        self.wrecks().condition("house").unwrap()
    }
    fn kinds(&self) -> BTreeMap<String, usize> {
        let mut out = BTreeMap::new();
        for r in &self.wrecks().log.rows {
            *out.entry(format!("{:?}", r.kind)).or_default() += 1;
        }
        out
    }
}
/// Four by six by four cubes of 4 m: 24 m high.
fn tower(traits: Value) -> Town {
    Town::new(blocks([4, 6, 4], 4.), [100., 0., 50.], traits)
}

#[test]
fn a_model_stays_whole_until_a_piece_is_worn_out() {
    let mut t = tower(json!({}));
    assert_eq!((t.now().health, t.now().standing), (1000., 96));
    assert!(t.wrecks().is_empty() && t.state.snapshot()[4] == 1);
    // Damage counts in full, and beside the model it does nothing.
    assert_eq!(t.strike(None, [100., 10., 70.], 3., 50.), 0);
    assert_eq!(t.strike(None, [100., 10., 59.], 3., 4.), 1);
    assert!((t.now().health - 996.).abs() < 0.01, "{:?}", t.now());
    t.step(4);
    assert!(t.wrecks().pieces("house", 1.).is_none() && t.physics.len() == 1);
    // A hit that is stronger than what it reaches spreads until all of it counts.
    t.strike(Some("house"), [100., 10., 58.], 1., 60.);
    let c = t.now();
    assert!(c.broken && c.standing < 96 && (c.health - 936.).abs() < 0.05, "{c:?}");
    let shown = t.wrecks().pieces("house", 1.).unwrap();
    assert_eq!(shown.joints.len(), 97);
    assert_eq!(shown.joints[96], Mat4::ZERO);
}

#[test]
fn a_piece_flies_off_lands_and_then_costs_nothing() {
    let mut t = tower(json!({}));
    t.strike(Some("house"), [100., 14., 58.], 2., 25.);
    t.step(1);
    assert!(t.now().broken && t.physics.len() > 1, "{:?} {:?}", t.now(), t.kinds());
    // Its own body is what is left of it, on the layer that it had.
    let own = t.physics.body("house").unwrap();
    assert!(own.kind == BodyKind::Static && own.layer == 4 && matches!(own.shape, Shape::Mesh { .. }));
    let (a, b) = (t.wrecks().pieces("house", 0.).unwrap(), t.wrecks().pieces("house", 1.).unwrap());
    assert!(a.version != b.version && a.joints != b.joints);
    t.step(900);
    let w = &t.wrecks().live["house"];
    assert!(!w.moves() && t.physics.len() == 1, "{w:?}");
    let (a, b) = (t.wrecks().pieces("house", 0.).unwrap(), t.wrecks().pieces("house", 1.).unwrap());
    assert!(a.version == b.version && Arc::ptr_eq(&a.joints, &b.joints));
    // Nothing hangs in the air or sank into the ground.
    let table = &t.wrecks().defs["house"].table;
    for (&p, m) in &w.lies {
        let y = m.at(table.parts[p as usize].center).y;
        assert!((0.5..4.5).contains(&y), "{p} lies at {y}");
    }
    assert!(t.now().standing > 88, "{:?}", t.now());
    // Rubble in the way takes nothing off a blow to the building.
    let health = t.now().health;
    t.strike(Some("house"), [100., 1., 58.], 14., 50.);
    assert!((t.now().health - health + 50.).abs() < 0.05, "{health} {:?}", t.now());
}

#[test]
fn what_loses_its_support_falls_and_a_worn_out_tower_comes_down() {
    let mut t = tower(json!({"collapse": 0.}));
    // The whole ground floor goes: nothing carries the rest.
    for x in [94., 98., 102., 106.] {
        for z in [44., 48., 52., 56.] {
            t.strike(Some("house"), [x, 2., z], 1., 11.);
        }
    }
    assert!(t.now().standing <= 82, "{:?}", t.now());
    t.step(60);
    assert!(t.now().standing < 40, "{:?} {:?}", t.now(), t.kinds());

    let mut t = tower(json!({"collapse": 0.4}));
    t.strike(Some("house"), [100., 12., 50.], 30., 500.);
    t.step(10);
    assert!(!t.now().falling);
    t.strike(Some("house"), [100., 12., 50.], 30., 200.);
    t.step(4);
    assert!(t.now().falling);
    let mut most = 0;
    for _ in 0..900 {
        t.step(1);
        most = most.max(t.physics.len());
    }
    let (c, k) = (t.now(), t.kinds());
    println!("{c:?} {k:?} most bodies {most}");
    assert!(c.standing == 0 && c.moving == 0 && c.health == 0., "{c:?}");
    assert!(k["Collapse"] == 1 && k["Crumble"] > 20 && k["Land"] > 2, "{k:?}");
    let w = &t.wrecks().live["house"];
    let table = &t.wrecks().defs["house"].table;
    assert!(w.heaps[0].holds == 1. && w.heaps[0].shows == 1.);
    for (&p, m) in &w.lies {
        let at = m.at(table.parts[p as usize].center);
        assert!((-0.5..12.).contains(&at.y) && at.x.hypot(at.z) < 40., "{p} lies at {at}");
    }
}

#[test]
fn a_shot_goes_through_and_a_repair_brings_all_back() {
    let mut t = tower(json!({}));
    let blow = Strike { from: Vec3::new(60., 14., 52.), to: Vec3::new(140., 14., 52.), radius: 1., damage: 60., impulse: None, cause: 2 };
    t.with(|s, ctx| s.wrecks.strike(ctx, None, &blow));
    let w = &t.wrecks().live["house"];
    let gone: Vec<usize> = (0..96).filter(|&i| !w.stands(i)).collect();
    assert_eq!(gone.len(), 4, "{gone:?}");
    t.step(40);
    assert!(t.with(|s, ctx| s.wrecks.repair(ctx, "house")).unwrap());
    assert!(t.physics.len() == 1 && matches!(t.physics.body("house").unwrap().shape, Shape::Box { .. }));
    assert!(t.wrecks().pieces("house", 1.).is_none() && t.now().health == 1000.);
    t.step(5);
}

#[test]
fn a_save_continues_like_the_game_and_more_lumps_than_bodies_still_fall() {
    let mut a = tower(json!({}));
    a.strike(Some("house"), [100., 6., 58.], 8., 420.);
    a.step(25);
    let save = a.state.snapshot();
    assert_eq!(save[4], 3);
    let mut b = tower(json!({}));
    b.state.restore(&save).unwrap();
    assert_eq!(b.state.snapshot(), save);
    b.physics = a.physics.clone();
    b.tick = a.tick;
    a.step(120);
    b.step(120);
    assert_eq!(a.state.snapshot(), b.state.snapshot());
    // Without its bodies it makes them anew.
    b.physics = tower(json!({})).physics;
    b.step(2);
    // And with no room for any it still ends.
    let mut c = tower(json!({}));
    c.with(|s, ctx| assert!(s.wrecks.collapse(ctx, "house", 1)));
    for _ in 0..900 {
        c.tick += 1;
        c.with(|s, ctx| s.wrecks.before(ctx, 0)).unwrap();
        c.with(|s, ctx| s.wrecks.after(ctx)).unwrap();
    }
    let now = c.now();
    assert!(now.moving == 0 && now.standing == 0, "{now:?} {:?}", c.kinds());
}

#[test]
fn a_script_strikes_asks_and_reads_what_broke() {
    let mut t = tower(json!({}));
    let call = |t: &mut Town, method: &str, args: Value| t.with(|s, ctx| command(&mut s.wrecks, method, &args, ctx)).unwrap().unwrap();
    assert_eq!(call(&mut t, "strike", json!({"target": "nobody", "point": [0, 0, 0], "damage": 1}))["accepted"], false);
    assert_eq!(call(&mut t, "strike", json!({"target": "house", "damage": 1}))["accepted"], false);
    assert_eq!(call(&mut t, "strike", json!({"point": [100, 10, 58], "radius": 3, "damage": 80, "cause": 4}))["affected"], 1);
    t.step(3);
    let c = query(t.wrecks(), "condition", &json!({"target": "house"})).unwrap();
    assert!(c["available"] == true && c["broken"] == true && c["health"].as_f64().unwrap() < 921., "{c}");
    let b = query(t.wrecks(), "breaks", &json!({"after": 0})).unwrap();
    let n = b["count"].as_u64().unwrap() as usize;
    assert!(n > 0 && b["kind"].as_array().unwrap().len() == n && b["cause"][0] == 4 && b["material"][0] == "concrete", "{b}");
    assert_eq!(query(t.wrecks(), "breaks", &json!({"after": b["through"]})).unwrap()["count"], 0);
    assert_eq!(call(&mut t, "collapse", json!({"target": "house"}))["affected"], 1);
    assert_eq!(call(&mut t, "repair", json!({"target": "house"}))["affected"], 1);
}
