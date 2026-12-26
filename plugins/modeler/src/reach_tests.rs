//! Parts that reach between two others, once the model stands in a scene.
use super::{place, tests::Lab};
use crate::kernel::{eval, model::Model, recipe};
use engine::error::Args;
use glam::{DAffine3, DQuat, DVec3};
use serde_json::{Value, json};

const DIGGER: &str = include_str!("kernel/eval/samples/digger.psy");
const MAST: &str = include_str!("kernel/eval/samples/mast.psy");

fn model(source: &str) -> Model {
    let run = recipe::program(source, &Default::default()).unwrap_or_else(|e| panic!("{e:?}"));
    eval::evaluate(&run.doc, &mut Default::default()).unwrap_or_else(|e| panic!("{e:?}")).0
}
fn build(lab: &Lab, source: &str, place: Value) -> Value {
    lab.build(json!({"id":"model","source":source,"views":[],"quality":"draft","place":place})).unwrap()
}
/// A game script that drives joints: `[name, speed]` in each stretch of ticks.
fn drive(stretches: &[(u32, &[(&str, f64)])]) -> String {
    let rows: Vec<Value> = stretches.iter().map(|(until, all)| json!({"until":until,"all":all.iter().map(|(k, v)| (format!("m.{k}"), json!(v))).collect::<serde_json::Map<_, _>>()})).collect();
    format!(
        "const rows = {}
function step(f) {{
  const row = rows.find((r) => f.tick <= r.until), joints = {{}}
  for (const k in row?.all) joints[k] = {{ motorSpeed: row.all[k], [KIND[k] === \"slider\" ? \"maxForce\" : \"maxTorque\"]: 1e6 }}
  return {{ state: f.state, joints }}
}}
return {{ step }}",
        json!(rows)
    )
}
struct Game<'a> {
    lab: &'a Lab,
    run: String,
    tick: u64,
}
impl<'a> Game<'a> {
    fn new(lab: &'a Lab, model: &Model, script: &str) -> Self {
        let kinds: serde_json::Map<String, Value> = model.parts.iter().filter_map(|p| Some((format!("m.{}", p.name), json!(p.joint.as_ref()?.kind)))).collect();
        let script = format!("const KIND = {}\n{script}", json!(kinds));
        lab.put("scene.patch", json!({"base":lab.head(),"ops":[{"op":"script.set","id":"game","source":script}]})).unwrap();
        let run = lab.put("run.start", json!({"seat":0})).unwrap().text("run").unwrap().to_owned();
        Self { lab, run, tick: 0 }
    }
    fn step(&mut self, ticks: u64) {
        let out = self.lab.put("run.step", json!({"run":self.run,"ticks":ticks,"expectedTick":self.tick})).unwrap();
        self.tick += ticks;
        assert_eq!(out["tick"], self.tick, "{out}");
    }
    fn at(&self, id: &str) -> DAffine3 {
        let row = self.lab.call("play.actors", json!({"run":self.run,"id":id,"fields":["translation","rotation"]})).unwrap()["rows"][0].clone();
        let read = |k: &str| serde_json::from_value::<Vec<f64>>(row[k].clone()).unwrap_or_else(|e| panic!("{id} {e} {row}"));
        DAffine3::from_rotation_translation(DQuat::from_slice(&read("rotation")).normalize(), DVec3::from_slice(&read("translation")))
    }
    /// The most that a part of the model `root` which reaches is away from where its two ends, as
    /// they are in the game, put it: at its start and at its tip, in metres.
    fn stray(&self, m: &Model, root: &str) -> f64 {
        let of = m.bodies();
        let rest = m.world(&Default::default());
        let lead = |i: usize| of.iter().position(|b| *b == of[i]).unwrap();
        let entity = |i: usize| {
            let l = lead(i);
            let base = m.parts[l].joint.is_none() && m.parts[l].reach.is_none();
            let (id, from) = if base { (root.to_owned(), DVec3::ZERO) } else { (format!("{root}.{}", m.parts[l].name), rest[l].translation) };
            self.at(&id) * DAffine3::from_translation(rest[i].translation - from)
        };
        let mut worst = 0f64;
        for (i, p) in m.parts.iter().enumerate() {
            let Some(r) = &p.reach else { continue };
            let (near, far) = (entity(p.parent.unwrap()), entity(r.to));
            let want = near * r.local(&near, &far);
            let has = entity(i);
            let tip = r.way.normalize() * crate::kernel::reach::extent(p)[1];
            for point in [DVec3::ZERO, tip] {
                worst = worst.max(want.transform_point3(point).distance(has.transform_point3(point)));
            }
        }
        worst
    }
}

#[test]
fn a_running_game_moves_them_with_the_joints() {
    for (source, stretches, joint) in [
        (DIGGER, &[(63, &[("boom", 0.4), ("stick", -0.5), ("bucket", 0.6)][..]), (126, &[("boom", -0.5), ("stick", 0.6), ("bucket", -0.9)]), (200, &[("boom", 0.), ("stick", 0.), ("bucket", 0.)])][..], "boom"),
        (MAST, &[(63, &[("inner", 0.5), ("carriage", 0.5)][..]), (126, &[("inner", 0.4), ("carriage", -0.2)]), (200, &[("inner", 0.), ("carriage", 0.)])][..], "inner"),
    ] {
        let lab = Lab::new();
        lab.put("scene.patch", json!({"base":lab.head(),"ops":[{"op":"terrain.configure","value":{"form":"flat"}}]})).unwrap();
        let built = build(&lab, source, json!({"as":"m"}));
        println!("{:#}\n{:#}", built["placed"]["bodies"], built["notices"]);
        let m = model(source);
        let mut game = Game::new(&lab, &m, &drive(stretches));
        let start = game.at(&format!("m.{joint}"));
        let mut moving = vec![];
        for _ in 0..10 {
            game.step(12);
            moving.push(game.stray(&m, "m"));
        }
        let end = game.at(&format!("m.{joint}"));
        assert!(start.translation.distance(end.translation) > 0.2 || start.matrix3.x_axis.distance(end.matrix3.x_axis) > 0. || start.matrix3.y_axis.distance(end.matrix3.y_axis) > 0.05, "nothing moved");
        game.step(120);
        let still = game.stray(&m, "m");
        moving.sort_by(f64::total_cmp);
        println!("off by {:.3} mm in motion, at most {:.3}, and {:.4} mm at rest", moving[7] * 1e3, moving[9] * 1e3, still * 1e3);
        // They go on as before in the tick in which a joint changes its speed.
        assert!(still < 1e-4 && moving[7] < 1e-4 && moving[9] < 2e-3, "{moving:?} {still}");
    }
}

#[test]
fn placing_again_changes_nothing_and_a_plain_model_loses_the_script() {
    let lab = Lab::new();
    build(&lab, DIGGER, json!({"as":"m"}));
    let bound = |lab: &Lab| {
        let p = lab.project();
        p.scene.entities.iter().filter(|e| e.components.driver.as_ref().is_some_and(|d| d.bindings.contains_key("reach"))).map(|e| e.id.clone()).collect::<Vec<_>>()
    };
    assert_eq!(bound(&lab), ["m"]);
    let p = lab.project();
    let rod = p.by_id("m.lift_rod").unwrap();
    assert!(rod.components.body.is_none() && rod.parent.as_deref() == Some("m.boom"));
    // The player draws each where it is, not where the body is.
    let anchor = world::visual::placement::Anchor::new(&p, rod).unwrap();
    assert_eq!(anchor.controller.as_deref(), Some("m.lift_rod"));
    let before = json!(p.scene.entities);
    let again = build(&lab, DIGGER, json!({"as":"m"}));
    assert_eq!(json!(lab.project().scene.entities), before, "{}", again["notices"]);
    // Two joined posts and a loose arm have nothing that reaches.
    let plain = "const a = part(\"base\", box(1, 0.2, 1).on([0, 0, 0]))\npart(\"boom\", box(0.2, 0.2, 1).at([0, 0.5, 0]), { parent: a, joint: hinge({ axis: \"x\", at: [0, 0.5, 0] }) })";
    build(&lab, plain, json!({"as":"m"}));
    assert!(bound(&lab).is_empty());
    assert_eq!(lab.project().scene.entities.iter().filter(|e| e.id.starts_with("m.") || e.id == "m").count(), 2);
    build(&lab, DIGGER, json!({"as":"m"}));
    assert_eq!(bound(&lab), ["m"]);
}

/// The player draws the masked pieces of the asset, moved by the visual.
#[test]
fn each_piece_shows_its_metal_where_it_stands() {
    for source in [DIGGER, MAST] {
        let lab = Lab::new();
        build(&lab, source, json!({"as":"m"}));
        let (m, p) = (model(source), lab.project());
        let set = super::mesh::read(&super::cheap_tests::asset(&lab, "model").2, 0).unwrap().set.whole();
        for part in &m.parts {
            let Some(r) = &part.reach else { continue };
            let visual = p.by_id(&format!("m.{}", part.name)).unwrap().components.visual.clone().unwrap();
            let shift = DVec3::from(visual.translation.map(f64::from));
            let way = r.way.normalize();
            let (mut along, mut aside) = ([f64::MAX, f64::MIN], 0f64);
            for t in (0..set.triangles.len()).filter(|&t| visual.section_mask >> set.material(t) & 1 == 1) {
                for &i in &set.triangles[t] {
                    let at = set.positions[i as usize].as_dvec3() + shift;
                    along = [along[0].min(at.dot(way)), along[1].max(at.dot(way))];
                    aside = aside.max(at.reject_from(way).length());
                }
            }
            let want = crate::kernel::reach::extent(part);
            let wide = part.solid.points.iter().map(|q| q.reject_from(way).length()).fold(0., f64::max);
            let off = (along[0] - want[0]).abs().max((along[1] - want[1]).abs()).max((aside - wide).abs());
            assert!(off < 2e-3, "{}: {along:?} {aside} instead of {want:?} {wide}", part.name);
        }
    }
}

/// The game look moves the pieces of the asset itself, in any pose.
#[test]
fn a_picture_in_the_game_look_has_each_piece_where_the_pose_puts_it() {
    use super::pictures;
    use crate::kernel::preview::plan;
    for (source, pose) in [(DIGGER, json!({"boom":-20,"stick":45,"bucket":-50})), (MAST, json!({"inner":1.4,"carriage":1.2})), (MAST, json!({}))] {
        let lab = Lab::new();
        lab.build(json!({"id":"model","source":source,"views":[],"quality":"draft"})).unwrap();
        let (m, p) = (model(source), lab.project());
        let asset = &p.assets["model"];
        let bytes = engine::assets::bytes(&lab.project_root(), asset).unwrap();
        let set = super::mesh::read(&super::cheap_tests::asset(&lab, "model").2, 0).unwrap().set.whole();
        let ask = json!({"views":[{"view":"hero","pose":pose}]});
        let plan = plan(&m, &pictures::shots(&m, &ask, &[]).unwrap(), [320; 2]).unwrap();
        let bodies = super::game::bodies(&m, &plan.stands[0], &place::owners(&m, asset, &bytes).unwrap()).unwrap();
        let size = |all: &mut dyn Iterator<Item = DVec3>| all.fold([DVec3::MAX, DVec3::MIN], |[lo, hi], p| [lo.min(p), hi.max(p)]);
        let drawn: Vec<[DVec3; 2]> = bodies
            .iter()
            .map(|(at, mask)| size(&mut (0..set.triangles.len()).filter(|&t| mask >> set.material(t) & 1 == 1).flat_map(|t| set.triangles[t]).map(|i| at.transform_point3(set.positions[i as usize].as_dvec3()))))
            .collect();
        let world = m.world(&pose.as_object().unwrap().iter().map(|(k, v)| {
            let v = v.as_f64().unwrap();
            (k.clone(), if source == DIGGER { v.to_radians() } else { v })
        }).collect());
        for (i, part) in m.parts.iter().enumerate().filter(|(_, p)| p.reach.is_some()) {
            let want = size(&mut part.solid.points.iter().map(|q| world[i].transform_point3(*q)));
            let near = drawn.iter().map(|d| d[0].distance(want[0]).max(d[1].distance(want[1]))).fold(f64::MAX, f64::min);
            assert!(near < 2e-3, "{} is drawn {near} m away", part.name);
        }
    }
}

/// A boom that somebody left raised in the scene has its rams with it.
#[test]
fn an_open_joint_keeps_its_rams_when_the_model_is_placed_again() {
    let lab = Lab::new();
    build(&lab, DIGGER, json!({"as":"m"}));
    let p = lab.project();
    let mut boom = json!(p.by_id("m.boom").unwrap().components.transform);
    boom["rotation"] = json!(DQuat::from_rotation_x(0.3).to_array());
    lab.put("scene.patch", json!({"base":lab.head(),"ops":[{"op":"component.set","entity":"m.boom","component":"Transform","value":boom}]})).unwrap();
    build(&lab, &DIGGER.replace("wear: 0.25", "wear: 0.2").replace("0.9, 0.12, 0.9", "0.9, 0.12, 0.95"), json!({"as":"m"}));
    let p = lab.project();
    let m = model(DIGGER);
    let want = m.world(&[("boom".to_owned(), 0.3)].into());
    let i = m.find("lift_rod").unwrap();
    let up = m.find("boom").unwrap();
    let local = want[up].inverse() * want[i];
    let t = &p.by_id("m.lift_rod").unwrap().components.transform;
    let at = DVec3::from(t.translation.map(f64::from));
    assert!(at.distance(local.translation) < 1e-4, "{at} {}", local.translation);
    assert!(DQuat::from_array(t.rotation.map(f64::from)).angle_between(DQuat::from_mat3(&local.matrix3)) < 1e-3);
}

#[test]
fn a_model_with_many_pieces_shows_the_chain_with_the_first() {
    // The mast needs more pieces than a scene can tell apart.
    let m = model(MAST);
    assert!(place::pieces(&m) > place::SECTIONS);
    let few = place::condense(&m).unwrap();
    assert!(place::pieces(&few) <= place::SECTIONS, "{}", place::pieces(&few));
    // What was joined still lies where it did.
    let pose = [("inner".to_owned(), 0.7), ("carriage".to_owned(), 0.3)].into();
    let (a, b) = (m.world(&pose), few.world(&pose));
    for name in ["rear_right", "rear_right_2", "front_hose", "carriage"] {
        let (i, k) = (m.find(name).unwrap(), few.find(name).unwrap());
        assert!(a[i].translation.distance(b[k].translation) < 1e-9, "{name}");
    }
    let lab = Lab::new();
    build(&lab, MAST, json!({"as":"m"}));
    let p = lab.project();
    let mask = |id: &str| p.by_id(id).unwrap().components.visual.as_ref().unwrap().section_mask;
    assert_eq!(mask("m.rear_right"), mask("m.rear_right_3"));
    assert_ne!(mask("m.rear_right"), mask("m.rear_left"));
    assert_eq!(mask("m.rear_right").count_ones(), 1);
}

/// One model placed once and copied, `count` in all, 6 m apart.
fn crowd(lab: &Lab, source: &str, count: usize) {
    build(lab, source, json!({"as":"m0"}));
    let list = json!(lab.project().scene.entities).as_array().unwrap().clone();
    let one = json!(list.iter().filter(|e| e["id"] == "m0" || e["id"].as_str().unwrap().starts_with("m0.")).collect::<Vec<_>>()).to_string();
    let mut ops = vec![];
    for k in 1..count {
        let mut copy: Vec<Value> = serde_json::from_str(&one.replace("\"m0\"", &format!("\"m{k}\"")).replace("\"m0.", &format!("\"m{k}."))).unwrap();
        for e in &mut copy {
            // What hangs on another moves with it.
            if e["parent"].is_null() {
                for (axis, by) in [(0, k % 20), (2, k / 20)] {
                    let at = &mut e["components"]["Transform"]["translation"][axis];
                    *at = json!(at.as_f64().unwrap() + 6. * by as f64);
                }
            }
            let mut op = json!({"op":"create","id":e["id"],"components":e["components"]});
            if !e["parent"].is_null() {
                op["parent"] = e["parent"].clone();
            }
            ops.push(op);
        }
    }
    let mut play = json!(lab.project().game.play);
    let ties = play["physics"]["joints"].as_array().unwrap().clone();
    let one = json!(ties).to_string();
    let copies = (1..count).flat_map(|k| serde_json::from_str::<Vec<Value>>(&one.replace("\"m0\"", &format!("\"m{k}\"")).replace("\"m0.", &format!("\"m{k}."))).unwrap());
    play["physics"]["joints"] = ties.iter().cloned().chain(copies).collect();
    ops.push(json!({"op":"game.set","field":"play","value":play}));
    lab.put("scene.patch", json!({"base":lab.head(),"ops":ops})).unwrap();
}

/// A game for the web has few steps for its scripts. Its other limits end at
/// about as many models.
#[test]
fn a_yard_full_of_them_starts_and_moves_within_the_limits_of_the_web() {
    let lab = Lab::new();
    lab.put("scene.patch", json!({"base":lab.head(),"ops":[{"op":"game.set","field":"budgets","value":{"profile":"web"}}]})).unwrap();
    crowd(&lab, DIGGER, 50);
    assert_eq!(lab.project().budgets().simulation.vm_scale(), 1);
    let m = model(DIGGER);
    let names: Vec<(String, f64)> = (0..50).map(|k| (format!("m{k}.stick"), 0.3)).collect();
    let script = format!("const all = {}\nreturn {{ step: (f) => ({{ state: f.state, joints: Object.fromEntries(all.map(([k, v]) => [k, {{ motorSpeed: v, maxTorque: 1e6 }}])) }}) }}", json!(names));
    let mut game = Game::new(&lab, &m, &script);
    let before = game.at("m49.stick");
    game.step(60);
    assert!(before.matrix3.y_axis.distance(game.at("m49.stick").matrix3.y_axis) > 0.1);
    assert!(game.stray(&m, "m49") < 1e-4, "{}", game.stray(&m, "m49"));
}

/// What many of them cost a tick, printed for the documentation.
#[test]
#[ignore = "a measurement"]
fn cost_of_many_at_rest() {
    let count = std::env::var("MANY").ok().and_then(|n| n.parse().ok()).unwrap_or(100);
    for reach in [false, true] {
        let lab = Lab::new();
        let plain = DIGGER.split("// Each half").next().unwrap();
        crowd(&lab, if reach { DIGGER } else { plain }, count);
        let run = lab.put("run.start", json!({"seat":0})).unwrap().text("run").unwrap().to_owned();
        lab.put("run.step", json!({"run":run,"ticks":300,"expectedTick":0})).unwrap();
        let mut best = f64::MAX;
        for n in 0..8u64 {
            let clock = std::time::Instant::now();
            lab.put("run.step", json!({"run":run,"ticks":60,"expectedTick":300 + n * 60})).unwrap();
            best = best.min(clock.elapsed().as_secs_f64() * 1e3 / 60.);
        }
        println!("{count} models, reach {reach}: {best:.3} ms a tick");
    }
}

/// Far away a ram is a moving part of its own, so it still goes with the arm.
#[test]
fn a_far_level_keeps_them_apart_from_what_they_hang_on() {
    let lab = Lab::new();
    let source = format!("{DIGGER}\nfinish({{ levels: [{{ triangles: 900, shell: true }}] }})");
    lab.build(json!({"id":"model","source":source,"views":[],"quality":"draft"})).unwrap();
    let (_, _, asset) = super::cheap_tests::asset(&lab, "model");
    let low = super::mesh::read(&asset, 1).unwrap().set.whole();
    for part in ["lift_barrel", "lift_rod", "crowd_barrel", "crowd_rod", "curl_barrel", "curl_rod"] {
        let node = asset.model.rig.nodes.iter().position(|n| n.name == part).unwrap();
        let of = |t: usize| asset.model.pieces[low.material(t) as usize].node == Some(node);
        let count = (0..low.triangles.len()).filter(|&t| of(t) && low.cross(t).length() > 1e-12).count();
        assert!(count >= 8, "{part} has {count} triangles");
    }
}

#[test]
fn an_exported_file_has_the_motion_in_its_clips_and_says_what_it_cannot() {
    let lab = Lab::new();
    let build = |source: &str, id: &str| {
        lab.build(json!({"id":id,"source":source,"views":[],"quality":"draft"})).unwrap();
        lab.put("model.export", json!({"id":id,"path":format!("dist/{id}.glb")})).unwrap()
    };
    let told = |out: &Value| out["notices"].as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_owned()).find(|n| n.contains("reach between two others")).unwrap();
    let out = build(MAST, "mast");
    assert!(told(&out).contains("clips have their motion") && !told(&out).contains("rear_right_2"), "{}", told(&out));
    // Every piece of the chain is there, on a track of its own.
    let file = std::fs::read(lab.project_root().join("dist/mast.glb")).unwrap();
    let long = u32::from_le_bytes(file[12..16].try_into().unwrap()) as usize;
    let text: Value = serde_json::from_slice(&file[20..20 + long]).unwrap();
    let node = text["nodes"].as_array().unwrap().iter().position(|n| n["name"] == "rear_right_3").unwrap();
    assert!(text["animations"][0]["channels"].as_array().unwrap().iter().any(|c| c["target"]["node"] == node));
    let still = build(DIGGER.split("clip(\"dig\"").next().unwrap(), "digger");
    assert!(told(&still).contains("stand as they do at rest"), "{}", told(&still));
}

const PUMP: &str = include_str!("kernel/eval/samples/pump.psy");
const LIFT: &str = include_str!("kernel/eval/samples/lift.psy");
/// Two gears, a rack, and a leaf that opens the other way than the first.
const TRAIN: &str = r#"const base = part("base", box(3, 0.1, 0.4).at([0, 0.05, 0]))
part("second", cylinder(0.1, 0.05, { axis: "z" }).at([0.2, 0.5, 0]), { parent: base, joint: spin({ axis: "z", follows: { joint: "first", times: -3 } }) })
const first = part("first", cylinder(0.3, 0.05, { axis: "z" }).at([-0.3, 0.5, 0]), { parent: base, joint: spin({ axis: "z" }) })
part("cam", box(0.05, 0.2, 0.05).at([0.8, 0.5, 0]), { parent: base, joint: slider({ axis: "y", follows: { joint: first, values: [[0, 0], [180, 0.1], [360, 0]] } }) })
part("left", box(0.5, 1, 0.03).at([-1.1, 0.7, -0.3]), { parent: base, joint: hinge({ axis: "y", at: [-1.4, 0.7, -0.3], limits: [0, 100] }) })
part("right", box(0.5, 1, 0.03).at([1.1, 0.7, -0.3]), { parent: base, joint: hinge({ axis: "y", at: [1.4, 0.7, -0.3], follows: { joint: "left", times: -1 } }) })"#;

/// How far any part is from where the model has it when the joints that lead stand as they do in
/// the game, in metres. Also the values of those joints.
fn apart(game: &Game, m: &Model) -> (f64, Vec<f64>) {
    let rest = m.world(&Default::default());
    let has: Vec<DAffine3> = m.parts.iter().map(|p| game.at(&if p.joint.is_some() || p.reach.is_some() { format!("m.{}", p.name) } else { "m".into() })).collect();
    let mut pose = std::collections::BTreeMap::new();
    for (i, p) in m.parts.iter().enumerate() {
        let Some(j) = p.joint.as_ref().filter(|j| j.follows.is_none()) else { continue };
        let up = has[p.parent.unwrap()] * if m.parts[p.parent.unwrap()].joint.is_some() { DAffine3::IDENTITY } else { DAffine3::from_translation(rest[p.parent.unwrap()].translation) };
        let own = up.inverse() * has[i];
        let q = own.to_scale_rotation_translation().1;
        let x = if j.kind == crate::kernel::doc::JointKind::Slider { (own.translation - p.origin).dot(j.axis) } else { 2. * q.xyz().dot(j.axis).atan2(q.w) };
        pose.insert(p.name.clone(), x);
    }
    let want = m.world(&pose);
    let base = m.parts.iter().position(|p| p.joint.is_none() && p.reach.is_none()).unwrap();
    let root = has[base];
    let mut worst = 0f64;
    for (i, p) in m.parts.iter().enumerate().filter(|(_, p)| p.joint.is_some() || p.reach.is_some()) {
        worst = p.solid.points.iter().map(|&x| (root * want[i]).transform_point3(x).distance(has[i].transform_point3(x))).fold(worst, f64::max);
    }
    (worst, pose.into_values().collect())
}

#[test]
fn a_linkage_stands_in_the_game_as_the_joint_that_leads_puts_it() {
    for (source, stretches) in [
        (PUMP, &[(60, &[("lever", -0.35)][..]), (130, &[("lever", 0.3)]), (240, &[("lever", 0.)])][..]),
        (LIFT, &[(80, &[("arm", 0.5)][..]), (120, &[("arm", -0.4)]), (240, &[("arm", 0.)])][..]),
        (TRAIN, &[(130, &[("first", 3.), ("left", 0.7)][..]), (170, &[("first", -5.), ("left", -0.5)]), (240, &[("first", 0.), ("left", 0.)])][..]),
    ] {
        let lab = Lab::new();
        lab.put("scene.patch", json!({"base":lab.head(),"ops":[{"op":"terrain.configure","value":{"form":"flat"}}]})).unwrap();
        let built = build(&lab, source, json!({"as":"m"}));
        println!("{:#}\n{:#}", built["placed"]["bodies"], built["notices"]);
        let m = model(source);
        let mut game = Game::new(&lab, &m, &drive(stretches));
        let (mut moving, mut first) = (vec![], vec![]);
        let mut way = 0f64;
        for _ in 0..19 {
            game.step(10);
            let (off, at) = apart(&game, &m);
            moving.push(off);
            first = if first.is_empty() { at.clone() } else { first };
            way = at.iter().zip(&first).map(|(a, b)| (a - b).abs()).fold(way, f64::max);
        }
        assert!(way > 0.2, "nothing moved: {way}");
        game.step(110);
        let still = apart(&game, &m).0;
        println!("off by {:?} mm in motion and {:.3} mm at rest", moving.iter().map(|x| (x * 1e5).round() / 1e2).collect::<Vec<_>>(), still * 1e3);
        moving.sort_by(f64::total_cmp);
        assert!(still < 1e-3 && moving[14] < 2e-3 && moving[18] < 2e-2, "{moving:?} {still}");
    }
}

/// What a joint follows is in the record, the changes and a file, and stays when its part is restored.
#[test]
fn what_a_joint_follows_is_kept_told_and_exported() {
    let lab = Lab::new();
    let build = |mut a: Value| {
        a["id"] = json!("model");
        a["views"] = json!([]);
        a["quality"] = json!("draft");
        lab.build(a).unwrap()
    };
    let table = || lab.call("model.inspect", json!({"id":"model"})).unwrap().to_string();
    let first = build(json!({"source":TRAIN}));
    let other = build(json!({"source":TRAIN.replace("joint: \"left\", times: -1", "joint: \"left\", times: -0.5").replace("part(\"right\", box(0.5, 1,", "part(\"right\", box(0.5, 0.8,")}));
    let told = other["changes"].to_string();
    assert!(told.contains("follows left -0.5 times") && told.contains("follows left -1 times"), "{told}");
    let half = table();
    assert!(half.contains("follows left -0.5 times") && half.contains("follows first by 3 pairs"), "{half}");
    // A leaf alone has nothing to follow, and that is no error.
    build(json!({"only":["right"]}));
    // An older shape comes back into the model as it is now, like what it hangs on and touches.
    let back = build(json!({"restore":{"part":"right","revision":first["revision"]}}));
    assert_eq!(back["restored"]["right"], first["revision"], "{back}");
    assert!(table().contains("follows left -0.5 times") && !back["changes"].to_string().contains("follows"), "{}", back["changes"]);

    let clip = "\nclip(\"go\", { loop: true, tracks: { first: [[0, 0], [1, 180], [2, 360]], left: [[0, 0], [1, 90, \"smooth\"], [2, 0]] } })";
    build(json!({"source":format!("{TRAIN}{clip}")}));
    lab.put("model.export", json!({"id":"model","path":"dist/train.glb"})).unwrap();
    let file = std::fs::read(lab.project_root().join("dist/train.glb")).unwrap();
    let long = u32::from_le_bytes(file[12..16].try_into().unwrap()) as usize;
    let text: Value = serde_json::from_slice(&file[20..20 + long]).unwrap();
    let node = |name: &str| text["nodes"].as_array().unwrap().iter().position(|n| n["name"] == name).unwrap();
    let extras = |name: &str| text["nodes"][node(name)]["extras"]["joint"]["follows"].clone();
    assert_eq!((extras("right")["joint"].clone(), extras("right")["times"].clone(), extras("cam")["values"][1][1].clone()), (json!("left"), json!(-1.0), json!(0.1)), "{text}");
    for name in ["second", "cam", "right"] {
        assert!(text["animations"][0]["channels"].as_array().unwrap().iter().any(|c| c["target"]["node"] == node(name)), "{name}");
    }
}
