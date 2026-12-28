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
    fn ask(&self, method: &str, args: &Value) -> Option<Value> {
        let ctx = world::plugin::QueryCtx {
            tick: self.tick,
            seed: 7,
            stage: &self.stage,
            physics: &self.physics,
            poses: &self.poses,
            states: &self.none,
            registry: &self.plugins,
        };
        query(self.wrecks(), method, args, &ctx)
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
fn both_save_formats_restore_piece_numbers_and_reject_bad_joins() {
    let mut t = tower(json!({}));
    let field = Field { mode: FieldMode::Crumble, point: [94., 22., 56.], extent: [1.; 3], ..Default::default() };
    t.with(|s, ctx| s.wrecks.submit_field(ctx, Some("house"), field)).unwrap();
    let mut source = t.wrecks().clone();
    let w = source.live.get_mut("house").unwrap();
    assert!(!w.lies.is_empty());
    w.anchors.insert(2, true);
    w.rest_age.insert(3, 10);
    for (version, start) in [(0, b'['), (1, b'{')] {
        source.next_field = version;
        let save = source.save();
        assert_eq!(save[0], start);
        let mut loaded = t.wrecks().clone();
        loaded.clear();
        loaded.load(&save).unwrap();
        assert_eq!(loaded.save(), save);
        let mut bad = source.clone();
        bad.live.get_mut("house").unwrap().cut.insert(u32::MAX);
        assert!(loaded.load(&bad.save()).is_err());
        assert_eq!(loaded.save(), save);
    }
}

#[test]
fn drawing_uses_current_wrecks_in_each_snapshot_and_preserves_save_order() {
    let mut live = live::Live::default();
    let mut ordered = BTreeMap::new();
    for (version, id) in ["west", "east", "middle"].into_iter().enumerate() {
        let w: Lent<_> = Wreck { broken: true, version: version as u32, ..Default::default() }.into();
        ordered.insert(id.to_owned(), w.clone());
        live.ensure(id, || w);
        assert_eq!(live.shown(id).unwrap().version, version as u32);
        assert_eq!(serde_json::to_vec(&live).unwrap(), serde_json::to_vec(&ordered).unwrap());
    }
    let previous = live.clone();
    live.get_mut("west").unwrap().broken = false;
    assert!(live.shown("west").is_none());
    assert!(previous.shown("west").is_some());
    live.remove("east").unwrap();
    assert!(live.shown("east").is_none());
    assert_eq!(live.shown("middle").unwrap().version, 2);
    assert_eq!(previous.shown("east").unwrap().version, 1);
    assert!(live.shown("unknown").is_none());
    let loaded = live::Live::from(ordered);
    assert_eq!(serde_json::to_vec(&loaded).unwrap(), serde_json::to_vec(&previous).unwrap());
    assert_eq!(loaded.shown("west").unwrap().version, 0);
}

#[test]
fn queued_holes_sleep_until_a_body_slot_opens() {
    let mut t = tower(json!({}));
    let field = Field { mode: FieldMode::Crumble, point: [94., 22., 56.], extent: [1.; 3], ..Default::default() };
    t.with(|s, ctx| s.wrecks.submit_field(ctx, Some("house"), field)).unwrap();
    for _ in 0..60 {
        t.tick += 1;
        t.with(|s, ctx| s.wrecks.before(ctx, 0)).unwrap();
        t.with(|s, ctx| s.wrecks.after(ctx)).unwrap();
    }
    let prior = t.wrecks().clone();
    let w = &prior.live["house"];
    assert!(!w.moves() && !w.holes.is_empty());
    let save = prior.save();
    t.with(|s, ctx| s.wrecks.before(ctx, 0)).unwrap();
    t.with(|s, ctx| s.wrecks.after(ctx)).unwrap();
    assert!(w.shares(&t.wrecks().live["house"]));
    assert_eq!(t.wrecks().save(), save);

    // Restoring into a fresh physics world must recover the broken collider
    // even though the wake queue still cannot advance.
    t.physics = tower(json!({})).physics;
    t.with(|s, ctx| s.wrecks.before(ctx, 0)).unwrap();
    assert_eq!(t.physics.piece_owner("house"), Some("house"));
    assert!(w.shares(&t.wrecks().live["house"]));
    t.with(|s, ctx| s.wrecks.before(ctx, 1)).unwrap();
    assert!(t.wrecks().live["house"].holes.is_empty());
    assert_eq!(prior.save(), save);
}

#[test]
fn packed_cuts_keep_the_saved_order_and_do_not_expand_bad_indices() {
    let joins = [2048, 2047, 31, 64, 63, u32::MAX, 0, 64, 32];
    let mut expected = BTreeSet::from(joins);
    let mut actual: cuts::Cuts = serde_json::from_value(json!(joins)).unwrap();
    let previous = actual.clone();
    assert_eq!(serde_json::to_vec(&actual).unwrap(), serde_json::to_vec(&expected).unwrap());
    actual.retain(|i| i % 2 == 0);
    expected.retain(|i| i % 2 == 0);
    actual.extend([1, 65, 2047]);
    expected.extend([1, 65, 2047]);
    assert!(actual.iter().eq(expected));
    assert!(previous.contains(&u32::MAX) && !actual.contains(&u32::MAX));
    assert!(actual.contains(&65) && !previous.contains(&65));
}

#[test]
fn falling_rotations_round_like_normalize() {
    let mut seed = 1u32;
    for _ in 0..4096 {
        let q = DQuat::from_array(std::array::from_fn(|_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            f64::from(seed as i32 as f32)
        }));
        let got = Motion::new(DVec3::ZERO, q);
        assert_eq!(got.q.map(f32::to_bits), q.normalize().as_quat().to_array().map(f32::to_bits));
    }
}

#[test]
fn unchanged_rubble_keeps_its_collider_across_reshapes() {
    let mut t = tower(json!({}));
    let crumble = |t: &mut Town, x| {
        let field = Field { mode: FieldMode::Crumble, point: [x, 22., 56.], extent: [1.; 3], ..Default::default() };
        let n = t.with(|s, ctx| s.wrecks.submit_field(ctx, Some("house"), field)).unwrap().0;
        assert_eq!(n, 1);
        t.with(|s, ctx| s.wrecks.before(ctx, 0)).unwrap();
    };
    crumble(&mut t, 94.);
    let first = t.physics.own_solid("house", 96).unwrap().clone();
    let prior = t.wrecks().clone();
    let save = prior.save();
    t.with(|s, ctx| {
        s.wrecks.live.get_mut("house").unwrap().reshape = true;
        s.wrecks.before(ctx, 0)
    }).unwrap();
    assert!(Arc::ptr_eq(&first, t.physics.own_solid("house", 96).unwrap()));
    crumble(&mut t, 98.);
    assert!(!Arc::ptr_eq(&first, t.physics.own_solid("house", 96).unwrap()));
    assert_eq!(prior.save(), save);
}

#[test]
fn support_paths_match_the_union_solver_with_cuts_and_anchor_overrides() {
    let mut v = blocks([4, 6, 4], 3.);
    for (i, p) in v["parts"].as_array_mut().unwrap().iter_mut().enumerate() {
        p[0] = json!(p[0].as_f64().unwrap() + (i * 37 % 101) as f64 / 101.);
        p[1] = json!(p[1].as_f64().unwrap() + (i * 17 % 101) as f64 / 101.);
    }
    let t = Table::read(&v, Mat4::IDENTITY).unwrap();
    for pass in 0..12 {
        let stands = |i: usize| (i + pass) % 7 != 0;
        let joined = |j: usize| (j + pass) % 5 != 0;
        let anchor = |i: usize| t.parts[i].foot || i == 20 + pass;
        let actual = support::carry_anchored(&t, stands, joined, anchor);
        let nodes = t.parts.iter().enumerate().map(|(i, p)| support::UnionNode {
            center: p.center, mass: t.mass[i], anchored: stands(i) && anchor(i),
        }).collect::<Vec<_>>();
        let mut indices = Vec::new();
        let mut edges = Vec::new();
        for (i, j) in t.joins.iter().enumerate() {
            if stands(j.a) && stands(j.b) && joined(i) {
                indices.push(i);
                edges.push(support::UnionEdge { a: j.a, b: j.b, area: j.area });
            }
        }
        let reference = support::carry_union(&nodes, &edges);
        assert_eq!(actual.held, reference.held);
        let mut force = vec![0.; t.joins.len()];
        for (i, f) in indices.into_iter().zip(reference.force) {
            force[i] = f;
        }
        assert_eq!(actual.force, force);
    }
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
    for (&p, m) in w.lies.iter() {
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
fn an_ejected_block_trapped_in_a_falling_section_crumbles_on_contact() {
    let mut t = tower(json!({"collapse": 0.4}));
    t.strike(Some("house"), [100., 12., 50.], 30., 500.);
    t.step(10);
    t.strike(Some("house"), [100., 12., 50.], 30., 200.);
    for _ in 0..60 {
        t.tick += 1;
        t.with(|s, ctx| s.wrecks.before(ctx, 160)).unwrap();
        t.physics.step(&t.stage.terrain, -100.).unwrap();
        // Observe the actual solver contact before the destruction plugin consumes it.
        let groups = &t.wrecks().live["house"].groups;
        let trapped = groups.iter().filter(|g| g.thrown).find_map(|g| {
            let name = g.body("house");
            let mass = t.physics.body(&name)?.mass;
            let buried = t.physics.events().iter().any(|e| {
                if e.phase != world::physics::ContactPhase::Begin || e.penetration < 2. || e.impulse < mass * 6. {
                    return false;
                }
                let other = if e.a == name { &e.b } else if e.b == name { &e.a } else { return false };
                groups.iter().any(|h| h.parts.len() > 1 && h.body("house") == *other)
            });
            buried.then(|| (g.parts[0] as usize, name))
        });
        t.with(|s, ctx| s.wrecks.after(ctx)).unwrap();
        if let Some((part, body)) = trapped {
            assert!(matches!(t.wrecks().live["house"].place[part], Place::Crumbles(_)));
            assert!(t.physics.body(&body).is_none());
            return;
        }
    }
    panic!("no ejected block was trapped in a falling section");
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
    for (&p, m) in w.lies.iter() {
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
    let c = t.ask("condition", &json!({"target": "house"})).unwrap();
    assert!(c["available"] == true && c["broken"] == true && c["health"].as_f64().unwrap() < 921., "{c}");
    let b = t.ask("breaks", &json!({"after": 0})).unwrap();
    let n = b["count"].as_u64().unwrap() as usize;
    assert!(n > 0 && b["kind"].as_array().unwrap().len() == n && b["cause"][0] == 4 && b["material"][0] == "concrete", "{b}");
    assert_eq!(t.ask("breaks", &json!({"after": b["through"]})).unwrap()["count"], 0);
    assert_eq!(call(&mut t, "collapse", json!({"target": "house"}))["affected"], 1);
    assert_eq!(call(&mut t, "repair", json!({"target": "house"}))["affected"], 1);
}

#[test]
fn breakable_emits_gpu_debris_packets_and_rebuilds_on_restore() {
    let mut t = tower(json!({}));
    assert!(t.state.as_any().downcast_ref::<DestructionState>().unwrap().debris_packets.is_empty());
    t.strike(Some("house"), [100., 14., 58.], 2., 30.);
    // Run full SimPlugin post_physics so debris::publish populates GPU packets.
    t.tick += 1;
    t.with(|s, ctx| s.wrecks.before(ctx, 160)).unwrap();
    t.physics.step(&t.stage.terrain, -100.).unwrap();
    {
        let mut ctx = TickCtx {
            tick: t.tick,
            dt: 1. / world::HZ as f32,
            seed: 7,
            stage: &t.stage,
            physics: &mut t.physics,
            poses: &mut t.poses,
            other_states: &t.none,
            registry: &t.plugins,
        };
        DestructionPlugin.post_physics(t.state.as_mut(), &mut ctx).unwrap();
    }
    let packets = t.state.as_any().downcast_ref::<DestructionState>().unwrap().debris_packets.clone();
    assert!(!packets.is_empty(), "wreck breaks should automatically emit GPU debris packets");
    // Snapshot restore deterministically rebuilds the exact same GPU packets.
    let save = t.state.snapshot();
    let mut restored = tower(json!({}));
    restored.state.restore(&save).unwrap();
    let rebuilt = &restored.state.as_any().downcast_ref::<DestructionState>().unwrap().debris_packets;
    assert_eq!(rebuilt.len(), packets.len());

    // Opting out with debris:false suppresses GPU debris packets while keeping the break log.
    let mut quiet = tower(json!({"debris": false}));
    quiet.strike(Some("house"), [100., 14., 58.], 2., 30.);
    quiet.tick += 1;
    let mut ctx = TickCtx {
        tick: quiet.tick,
        dt: 1. / world::HZ as f32,
        seed: 7,
        stage: &quiet.stage,
        physics: &mut quiet.physics,
        poses: &mut quiet.poses,
        other_states: &quiet.none,
        registry: &quiet.plugins,
    };
    DestructionPlugin.post_physics(quiet.state.as_mut(), &mut ctx).unwrap();
    assert!(quiet.state.as_any().downcast_ref::<DestructionState>().unwrap().debris_packets.is_empty());
}

#[test]
fn external_physics_impact_fractures_intact_building_automatically() {
    // 1. A gentle slow bump does NOT fracture an intact concrete tower.
    let mut gentle = tower(json!({}));
    let slow_crate = world::physics::Body {
        kind: BodyKind::Dynamic,
        shape: Shape::Box { half_extents: [0.5, 0.5, 0.5] },
        mass: 50.,
        velocity: [0., 0., -0.8],
        ..Default::default()
    };
    gentle.physics.insert("crate", &slow_crate, [100., 2., 57.1], [0., 0., 0., 1.]).unwrap();
    gentle.step(20);
    assert!(!gentle.now().broken && gentle.now().health == 1000., "{:?}", gentle.now());

    // 2. A heavy, fast vehicle/ram hitting an untouched building fractures it natively!
    let mut ram = tower(json!({}));
    let truck = world::physics::Body {
        kind: BodyKind::Dynamic,
        shape: Shape::Box { half_extents: [1.5, 1.2, 2.5] },
        mass: 4000.,
        velocity: [0., 0., -22.],
        ..Default::default()
    };
    ram.physics.insert("truck", &truck, [100., 4., 59.0], [0., 0., 0., 1.]).unwrap();
    ram.step(25);
    assert!(ram.now().broken && ram.now().standing < 96 && ram.now().health < 1000., "{:?}", ram.now());

    // 3. Setting impactDamage:false disables collision fracturing.
    let mut immune = tower(json!({"impactDamage": false}));
    immune.physics.insert("truck", &truck, [100., 4., 59.0], [0., 0., 0., 1.]).unwrap();
    immune.step(25);
    assert!(!immune.now().broken && immune.now().health == 1000., "{:?}", immune.now());
}

#[test]
fn multi_part_falling_lumps_use_compound_convex_colliders() {
    let mut t = tower(json!({"collapse": 0.}));
    // Knock out all ground-floor blocks so the 80-piece upper storeys detach as a multi-part lump.
    for x in [94., 98., 102., 106.] {
        for z in [44., 48., 52., 56.] {
            t.strike(Some("house"), [x, 2., z], 1., 11.);
        }
    }
    t.step(4);
    let mut saw_compound = false;
    for g in &t.wrecks().live["house"].groups {
        if g.parts.len() > 1 && g.parts.len() <= 128 && g.solid {
            let body = t.physics.body(&g.body("house")).unwrap();
            if matches!(body.shape, Shape::Compound { .. }) {
                saw_compound = true;
            }
        }
    }
    assert!(saw_compound, "multi-part detached lump (2..=128 pieces) should use Shape::Compound");
}

#[test]
fn fields_anchors_propagation_removal_and_partial_repair() {
    let call = |t: &mut Town, method: &str, args: Value| {
        t.with(|s, ctx| command(&mut s.wrecks, method, &args, ctx)).unwrap().unwrap()
    };

    // 1. Anchor field pins upper storeys in mid-air; ReleaseAnchor drops the foundation.
    let mut t = tower(json!({"collapse": 0.}));
    // Pin top storey (y >= 20) in mid-air.
    let r = call(&mut t, "applyField", json!({
        "target": "house", "shape": "box", "mode": "anchor",
        "point": [100, 22, 50], "extent": [10, 3, 10]
    }));
    assert_eq!(r["accepted"], true);
    assert!(r["affected"].as_u64().unwrap() >= 16);
    // Release ground floor anchors (y <= 4).
    let r = call(&mut t, "applyField", json!({
        "target": "house", "shape": "box", "mode": "releaseAnchor",
        "point": [100, 2, 50], "extent": [10, 3, 10]
    }));
    assert_eq!(r["accepted"], true);
    // Cut horizontal seam below top storey via strain field so lower storeys detach while top stays pinned.
    call(&mut t, "applyField", json!({
        "target": "house", "shape": "box", "mode": "crumble",
        "point": [100, 18, 50], "extent": [10, 2.2, 10]
    }));
    t.step(12);
    // Top storey (16 blocks) remains standing because it was dynamically anchored!
    assert_eq!(t.now().standing, 16, "anchored top storey should stay held: {:?}", t.now());

    // 2. Scheduled field + query + cancel + snapshot round-trip.
    let mut s = tower(json!({"propagation": 0.8}));
    let sched = call(&mut s, "applyField", json!({
        "target": "house", "shape": "sphere", "mode": "strain",
        "point": [100, 14, 58], "radius": 3.0, "amount": 120.0,
        "delay": 4, "duration": 3, "cause": 77
    }));
    assert_eq!(sched["accepted"], true);
    let fid = sched["affected"].as_u64().unwrap();
    let list = s.ask("fields", &json!({})).unwrap();
    assert_eq!(list["count"], 1);
    let snap = s.state.snapshot();
    let mut clone = tower(json!({"propagation": 0.8}));
    clone.state.restore(&snap).unwrap();
    assert_eq!(clone.ask("fields", &json!({})).unwrap()["count"], 1);
    // Cancel on clone; let original execute across ticks 4..=6.
    assert_eq!(call(&mut clone, "cancelField", json!({"field": fid}))["accepted"], true);
    assert_eq!(clone.ask("fields", &json!({})).unwrap()["count"], 0);
    s.step(10);
    assert!(s.now().broken && s.now().standing < 96, "{:?}", s.now());
    assert_eq!(s.ask("fields", &json!({})).unwrap()["count"], 0);

    // 3. Partial spatial repair respects physics clearance, then restores when clear.
    let mut rep = tower(json!({"collapse": 0.}));
    call(&mut rep, "applyField", json!({
        "target": "house", "shape": "sphere", "mode": "crumble",
        "point": [100, 14, 58], "radius": 3.0
    }));
    rep.step(14);
    let after_hole = rep.now().standing;
    assert!(after_hole < 96);
    // Place an obstacle inside the blown-out hole; partial repair must NOT restore obstructed pieces.
    let blocker = world::physics::Body {
        kind: BodyKind::Kinematic,
        shape: Shape::Box { half_extents: [3., 3., 3.] },
        ..Default::default()
    };
    rep.physics.insert("blocker", &blocker, [100., 14., 56.], [0., 0., 0., 1.]).unwrap();
    let blocked_repair = call(&mut rep, "applyField", json!({
        "target": "house", "shape": "sphere", "mode": "repair",
        "point": [100, 14, 58], "radius": 3.5
    }));
    let standing_blocked = rep.now().standing;
    assert!(standing_blocked < 96, "obstructed parts must not restore: {blocked_repair}");
    // Disable blocker and run partial repair again -> hole is restored!
    rep.physics.apply("blocker", world::physics::BodyAction::Enabled(false)).unwrap();
    let clear_repair = call(&mut rep, "applyField", json!({
        "target": "house", "shape": "sphere", "mode": "repair",
        "point": [100, 14, 58], "radius": 3.5
    }));
    assert_eq!(clear_repair["accepted"], true);
    assert!(rep.now().standing > standing_blocked, "cleared hole should repair back to standing");

    // 4. Removal-on-sleep dissolves resting chunks into rubble after removeAfterTicks.
    let mut clean = tower(json!({"removeAfterTicks": 15}));
    clean.strike(Some("house"), [100., 14., 58.], 2., 25.);
    clean.step(400);
    let w = &clean.wrecks().live["house"];
    assert!(w.lies.is_empty(), "resting chunks should dissolve into rubble after removeAfterTicks: {:?}", w.lies);
}

#[test]
fn multi_level_cluster_strength_multiplies_intra_cluster_joins() {
    let mut table_json = blocks([2, 2, 2], 4.);
    table_json["version"] = json!(2);
    table_json["levels"] = json!(2);
    // Two level-0 clusters (left x=0, right x=1) inside one level-1 parent.
    let mut clusters = vec![];
    for k in 0..2 {
        for j in 0..2 {
            for i in 0..2 {
                let _ = (j, k);
                clusters.push(json!([i, 0]));
            }
        }
    }
    table_json["clusters"] = json!(clusters);
    for join in table_json["joins"].as_array_mut().unwrap() {
        let a = join[0].as_u64().unwrap() as usize;
        let b = join[1].as_u64().unwrap() as usize;
        let same_c0 = (a % 2) == (b % 2);
        join.as_array_mut().unwrap().push(json!(if same_c0 { 0 } else { 1 }));
        join.as_array_mut().unwrap().push(json!(1.0));
    }
    let t = Table::read(&table_json, Mat4::IDENTITY).unwrap();
    assert_eq!(t.levels, 2);
    let inner = t.joins.iter().position(|j| j.level == 0).unwrap();
    let seam = t.joins.iter().position(|j| j.level == 1).unwrap();
    let m_inner = support::cluster_multiplier(&t, inner, 2.0);
    let m_seam = support::cluster_multiplier(&t, seam, 2.0);
    assert!(m_inner > m_seam, "inner cluster bond ({m_inner}) must be stronger than inter-cluster seam ({m_seam})");
}

#[test]
fn cross_entity_cluster_union_transfers_support_and_drops_deck_when_pillars_fail() {
    let mut p = world::fixtures::example();
    p.game.terrain = Some(Terrain { form: world::Landform::Flat, water: world::Water::Dry, ..Default::default() });
    p.scene.entities.clear();
    let asset = p.assets.values().next().cloned().unwrap_or_else(|| {
        serde_json::from_value(json!({"source": "assets/a", "digest": "0", "format": "model", "bytes": 1, "license": "own", "author": "own"})).unwrap()
    });
    // Pillars: 1x2x1 blocks of 2m (height 4m), bottom block has foot=1.
    let pillar_tbl = blocks([1, 2, 1], 2.);
    // Deck: 3x1x1 blocks of 2m (length 6m), NONE of its own blocks touch the ground (foot=0)!
    let mut deck_tbl = blocks([3, 1, 1], 2.);
    for part in deck_tbl["parts"].as_array_mut().unwrap() {
        part[7] = json!(0);
    }
    p.assets.insert("pillar.broken".into(), world::Asset { settings: json!({"breakable": pillar_tbl}), format: "model".into(), ..asset.clone() });
    p.assets.insert("deck.broken".into(), world::Asset { settings: json!({"breakable": deck_tbl}), format: "model".into(), ..asset });

    let mut physics = Physics::new(PhysicsConfig::default()).unwrap();
    let mut poses = BTreeMap::new();
    for (id, model_id, at, half, group) in [
        ("pillar_l", "pillar.broken", [-2., 0., 0.], [1., 2., 1.], "bridge"),
        ("pillar_r", "pillar.broken", [2., 0., 0.], [1., 2., 1.], "bridge"),
        ("deck", "deck.broken", [0., 4., 0.], [3., 1., 1.], "bridge"),
    ] {
        let mut e: Entity = serde_json::from_value(json!({"id": id, "name": id, "components": {
            "Transform": {"translation": at, "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]},
            "Visual": {"kind": "model", "asset": id, "form": "whole", "parts": [{"kind": "model", "asset": model_id, "form": "broken"}]},
            "Body": {"kind": "static", "layer": 4, "shape": {"type": "box", "halfExtents": half}}
        }})).unwrap();
        e.components.plugin_data.insert(
            "destruction.Breakable".into(),
            json!({"model": model_id, "health": 100., "reserve": 20., "collapse": 0., "clusterGroup": group}),
        );
        physics.insert(id, e.components.body.as_ref().unwrap(), at, [0., 0., 0., 1.]).unwrap();
        poses.insert(id.to_owned(), Presentation { translation: at, ..Default::default() });
        p.scene.entities.push(e);
    }
    p.game.plugin_configs.insert("destruction".into(), json!({}));
    let state = DestructionPlugin.init(&InitCtx { project: &p, config: &json!({}), seed: 7 }).unwrap();
    let mut town = Town { stage: Stage::from_project(&p), physics, poses, state, none: Default::default(), plugins: PluginRegistry::new(), tick: 0 };

    // Verify authored Cluster Union registration.
    let u = town.ask("unions", &json!({})).unwrap();
    assert_eq!(u["count"], 1);
    assert_eq!(u["groups"]["bridge"].as_array().unwrap().len(), 3);

    // Destroy pillar_l completely: deck remains standing, held across the union by pillar_r!
    town.strike(Some("pillar_l"), [-2., 2., 0.], 4., 200.);
    town.step(12);
    assert_eq!(town.wrecks().condition("pillar_l").unwrap().standing, 0);
    assert_eq!(town.wrecks().condition("deck").unwrap().standing, 3, "deck should stay supported by pillar_r across the Cluster Union");

    // Now destroy pillar_r: deck loses ALL union paths to ground and collapses without ever being struck!
    town.strike(Some("pillar_r"), [2., 2., 0.], 4., 200.);
    town.step(20);
    assert_eq!(town.wrecks().condition("pillar_r").unwrap().standing, 0);
    let deck_cond = town.wrecks().condition("deck").unwrap();
    assert!(deck_cond.broken && deck_cond.standing == 0, "deck should collapse once both union pillars fail: {deck_cond:?}");

    // Test dynamic unweld + union + snapshot round-trip.
    let call = |t: &mut Town, method: &str, args: Value| {
        t.with(|s, ctx| command(&mut s.wrecks, method, &args, ctx)).unwrap().unwrap()
    };
    assert_eq!(call(&mut town, "unweld", json!({"target": "deck"}))["accepted"], true);
    assert_eq!(town.ask("unions", &json!({})).unwrap()["groups"]["bridge"].as_array().unwrap().len(), 2);
    assert_eq!(call(&mut town, "union", json!({"group": "new_group", "targets": ["deck", "pillar_r"]}))["affected"], 2);
    let save = town.state.snapshot();
    let mut restored = DestructionPlugin.init(&InitCtx { project: &p, config: &json!({}), seed: 7 }).unwrap();
    restored.restore(&save).unwrap();
    let qctx = world::plugin::QueryCtx {
        tick: town.tick,
        seed: 7,
        stage: &town.stage,
        physics: &town.physics,
        poses: &town.poses,
        states: &town.none,
        registry: &town.plugins,
    };
    let u2 = query(&restored.as_any().downcast_ref::<DestructionState>().unwrap().wrecks, "unions", &json!({}), &qctx).unwrap();
    assert_eq!(u2["groups"]["new_group"].as_array().unwrap().len(), 2);
}

#[test]
fn destruction_cache_records_scrubs_and_plays_deterministically_without_physics() {
    let mut t = tower(json!({}));
    let call = |t: &mut Town, method: &str, args: Value| {
        t.with(|s, ctx| command(&mut s.wrecks, method, &args, ctx)).unwrap().unwrap()
    };
    // 1. Start recording while intact, strike & simulate 24 ticks, then stop recording.
    assert_eq!(call(&mut t, "cacheRecord", json!({"target": "house", "name": "demo"}))["accepted"], true);
    t.step(2);
    t.strike(Some("house"), [100., 14., 58.], 3., 120.);
    t.step(22);
    assert_eq!(call(&mut t, "cacheRecord", json!({"target": "house", "stop": true}))["accepted"], true);

    // 2. Export the recorded track and verify compact sparse frames + recorded break events.
    let exp = t.ask("cacheExport", &json!({"name": "demo"})).unwrap();
    assert_eq!(exp["available"], true);
    let track_json = exp["track"].clone();
    assert!(track_json["length"].as_u64().unwrap() >= 24);
    assert!(!track_json["events"].as_array().unwrap().is_empty());

    // 3. Load the track into a fresh scene and play it back with ZERO dynamic rigid bodies spawned!
    let mut replay = tower(json!({}));
    assert_eq!(call(&mut replay, "cacheLoad", json!({"name": "demo", "track": track_json}))["accepted"], true);
    assert_eq!(call(&mut replay, "cachePlay", json!({"target": "house", "name": "demo", "tick": 0, "rate": 1.0, "emitEvents": true}))["accepted"], true);
    // At tick 0 (before strike), the building renders as intact whole (`pieces == None`).
    assert!(replay.wrecks().pieces("house", 0.0).is_none());
    replay.step(15);
    assert!(replay.wrecks().pieces("house", 0.5).is_some(), "mid-collapse cache frame must show broken pieces");
    assert_eq!(replay.physics.len(), 1, "cached playback must spawn zero dynamic physics bodies");
    assert!(replay.ask("breaks", &json!({"after": 0})).unwrap()["count"].as_u64().unwrap() > 0, "playback should replay break events for GPU debris");

    // 4. Scrub backward to tick 0 -> intact again; scrub forward to tick 20 paused -> constant version!
    assert_eq!(call(&mut replay, "cacheSeek", json!({"target": "house", "tick": 0.0, "paused": true}))["accepted"], true);
    assert!(replay.wrecks().pieces("house", 0.0).is_none());
    assert_eq!(call(&mut replay, "cacheSeek", json!({"target": "house", "tick": 20.0, "paused": true}))["accepted"], true);
    let p_a = replay.wrecks().pieces("house", 0.0).unwrap();
    let p_b = replay.wrecks().pieces("house", 0.75).unwrap();
    assert_eq!(p_a.version, p_b.version, "paused playback must hold a constant version for zero TLAS refits");

    // 5. Snapshot + restore preserves cached tracks and playback cursor cleanly.
    let snap = replay.state.snapshot();
    let mut restored = tower(json!({}));
    restored.state.restore(&snap).unwrap();
    let p_restored = restored.wrecks().pieces("house", 0.0).unwrap();
    assert_eq!(p_restored.joints, p_a.joints);

    assert_eq!(call(&mut replay, "cacheStop", json!({"target": "house"}))["accepted"], true);
    assert!(replay.wrecks().pieces("house", 0.0).is_none());
}

#[test]
fn inspect_breakable_reports_stress_ratios_clusters_lumps_and_debug_lines() {
    let mut tbl = blocks([2, 3, 2], 4.);
    tbl["levels"] = json!(1);
    tbl["clusters"] = json!([[0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2]]);
    let mut t = Town::new(tbl, [10., 0., 20.], json!({"clusterStrength": 2.0}));

    // Intact inspection works without waking or mutating the intact building.
    let intact = t.ask("inspectBreakable", &json!({"target": "house", "lines": true, "clusters": true})).unwrap();
    assert_eq!(intact["available"], true);
    assert_eq!(intact["broken"], false);
    assert_eq!(intact["levels"], 1);
    assert_eq!(intact["parts"].as_array().unwrap().len(), 12);
    assert!(!intact["joins"].as_array().unwrap().is_empty());
    assert!(intact["maxStressRatio"].as_f64().unwrap() > 0.0);
    assert!(intact["debugLines"].as_array().unwrap().iter().any(|l| l["kind"] == "anchor"));
    assert!(intact["debugLines"].as_array().unwrap().iter().any(|l| l["kind"] == "cluster"));
    assert!(t.wrecks().is_empty(), "inspecting an intact building must not allocate live Wreck state");

    // Strike & step so a loose lump is airborne: inspect reports loose part, lump collider, and hull lines.
    t.strike(Some("house"), [10., 8., 22.], 3., 400.);
    t.step(4);
    let broken = t.ask("inspectBreakable", &json!({"target": "house", "lines": true, "hulls": true})).unwrap();
    assert_eq!(broken["broken"], true);
    assert!(broken["parts"].as_array().unwrap().iter().any(|p| p["state"] != "stands"));
    assert!(broken["joins"].as_array().unwrap().iter().any(|j| j["cut"] == true));
    assert!(!broken["lumps"].as_array().unwrap().is_empty(), "{broken}");
    assert!(broken["debugLines"].as_array().unwrap().iter().any(|l| l["kind"] == "hull"));
}

#[test]
fn fracture_on_release_is_opt_in_and_keeps_connected_heavy_sections() {
    let raw = json!({"model": "house.broken"});
    let legacy = BreakableComponent::read(&raw).unwrap();
    assert!(!legacy.fracture_on_release);
    assert!(serde_json::to_value(legacy).unwrap().get("fractureOnRelease").is_none());

    let town = tower(json!({"reserve": 1., "fractureOnRelease": true}));
    let def = &town.wrecks().defs["house"];
    assert!(def.traits.fracture_on_release);
    let t = &def.table;
    let mut w = Wreck::new(t);
    let mut upper = vec![];
    for (i, p) in t.parts.iter().enumerate() {
        if p.foot {
            // The remaining corner was the last footing. Its connection failed too.
            if i != 0 {
                w.place[i] = Place::Gone;
            }
            w.cut.extend(&t.touch[i]);
        } else {
            upper.push(i as u32);
            w.worn[i] = 0.55;
        }
    }
    let mut again = w.clone();
    let gravity = -9.81 * Vec3::Y;
    let groups = w.fracture(def, &upper, &upper, gravity).unwrap();
    assert_eq!(groups, again.fracture(def, &upper, &upper, gravity).unwrap());
    assert_eq!(groups.len(), 2);
    assert_eq!(w.lumps(t, &upper).len(), 2);
    let mut all = vec![];
    for (parts, spin) in groups {
        assert!(parts.len() >= 8 && w.lumps(t, &parts).len() == 1);
        assert!(spin.x > 0. && spin.z < 0. && spin.y == 0.);
        assert!(spin.length() <= 0.401);
        all.extend(parts);
    }
    all.sort_unstable();
    assert_eq!(all, upper);
}

#[test]
fn live_hold_keeps_the_last_pose_and_resumes_on_the_next_wreck_tick() {
    fn run(t: &mut Town, method: &str, args: Value) -> Value {
        t.with(|s, ctx| DestructionPlugin.script_command(s, method, &args, ctx)).unwrap()
    }
    fn step(t: &mut Town, held: bool) {
        t.tick += 1;
        let reply = run(t, "holdWrecks", json!({"on": held}));
        assert_eq!(reply["accepted"], true);
        t.with(|s, ctx| DestructionPlugin.pre_physics(s, ctx)).unwrap();
        t.physics.step(&t.stage.terrain, -100.).unwrap();
        t.with(|s, ctx| DestructionPlugin.post_physics(s, ctx)).unwrap();
    }
    fn packets(t: &Town) -> &[crate::debris::DebrisPacket] {
        &t.state.as_any().downcast_ref::<DestructionState>().unwrap().debris_packets
    }
    let mut a = tower(json!({"removeAfterTicks": 15}));
    let intact = a.state.snapshot();
    a.with(|s, _| s.config.loose_bodies = 0);
    assert_eq!(run(&mut a, "holdWrecks", json!({}))["code"], crate::MALFORMED);
    assert_eq!(run(&mut a, "cacheRecord", json!({"target":"house","name":"fall"}))["accepted"], true);
    a.strike(Some("house"), [100., 14., 58.], 2., 25.);
    let field = run(&mut a, "applyField", json!({
        "target": "house", "mode": "strain", "point": [106, 22, 56],
        "radius": 3.0, "amount": 120.0, "delay": 4, "duration": 3
    }));
    assert_eq!(field["effective"], 4);
    step(&mut a, false);
    assert!(a.now().moving > 0 && !packets(&a).is_empty());
    let pose = a.wrecks().pieces("house", 1.).unwrap();
    assert_ne!(pose.joints, a.wrecks().pieces("house", 0.).unwrap().joints);
    let mut b = tower(json!({"removeAfterTicks": 15}));
    b.state.restore(&a.state.snapshot()).unwrap();
    b.physics = a.physics.clone();
    b.tick = a.tick;
    step(&mut b, true);
    let frozen = b.wrecks().save();
    let chips = packets(&b).to_vec();
    assert_eq!(chips.len(), packets(&a).len());
    for (held, active) in chips.iter().zip(packets(&a)) {
        assert_eq!(held[0][3], 65_536. + a.tick as f32 - active[0][3]);
    }
    assert_eq!(run(&mut b, "collapse", json!({"target":"house"}))["code"], crate::BUSY);
    let saved = b.state.snapshot();
    b.state.restore(&intact).unwrap();
    assert!(b.wrecks().is_empty() && packets(&b).is_empty());
    b.state.restore(&saved).unwrap();
    assert_eq!(b.state.snapshot(), saved);
    assert_eq!(packets(&b), chips);
    // Longer than a chip lifetime. The odd length also shifts the world support pass by one.
    for _ in 1..211 {
        step(&mut b, true);
    }
    assert_eq!(b.wrecks().save(), frozen);
    assert_eq!(packets(&b), chips);
    for alpha in [0., 0.3, 1.] {
        let shown = b.wrecks().pieces("house", alpha).unwrap();
        assert_eq!(shown.version, pose.version);
        assert_eq!(shown.joints, pose.joints);
    }
    for i in 2..=180 {
        if i == 8 {
            for _ in 0..54 {
                step(&mut b, true);
            }
        }
        for t in [&mut a, &mut b] {
            step(t, false);
            if i == 9 {
                assert_eq!(run(t, "strike", json!({"target":"house","point":[100,18,50],"radius":4,"damage":250}))["effective"], i);
            }
            if i == 15 {
                assert_eq!(run(t, "cacheRecord", json!({"target":"house","stop":true}))["accepted"], true);
            }
        }
        if matches!(i, 2 | 4 | 6 | 9 | 15 | 180) {
            let mut resumed = b.wrecks().clone();
            resumed.clock = Clock::default();
            assert!(a.wrecks().save() == resumed.save(), "diverged at wreck tick {i}");
            assert_eq!(packets(&a).len(), packets(&b).len());
            for (active, resumed) in packets(&a).iter().zip(packets(&b)) {
                assert_eq!(a.tick - active[0][3] as u32, b.tick - resumed[0][3] as u32);
            }
        }
    }
    assert_eq!(a.ask("fields", &json!({})).unwrap()["count"], 0);
}

#[test]
fn live_hold_saves_before_the_first_hit_and_refuses_active_shared_bodies() {
    let mut t = tower(json!({}));
    let hold = |t: &mut Town, on| t.with(|s, ctx| command(&mut s.wrecks, "holdWrecks", &json!({"on":on}), ctx)).unwrap().unwrap();
    let untouched = t.state.snapshot();
    assert_eq!(hold(&mut t, false)["affected"], 0);
    assert_eq!(t.state.snapshot(), untouched);
    assert_eq!(hold(&mut t, true)["affected"], 1);
    let held = t.state.snapshot();
    t.state.restore(&untouched).unwrap();
    t.state.restore(&held).unwrap();
    assert_eq!(hold(&mut t, true)["affected"], 0);
    assert_eq!(hold(&mut t, false)["affected"], 1);
    assert_eq!(t.state.snapshot(), untouched);
    t.strike(Some("house"), [100., 14., 58.], 2., 25.);
    t.step(1);
    assert!(t.physics.len() > 1);
    let flying = t.state.snapshot();
    assert_eq!(hold(&mut t, true)["code"], crate::BUSY);
    assert_eq!(t.state.snapshot(), flying);
}
