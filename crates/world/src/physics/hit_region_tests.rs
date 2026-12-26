use super::*;
use crate::physics::animated::PoseCache;
use crate::physics::hit_region::{Link, MAX_HIT_REGION_LINKS, MAX_REGIONS_PER_LINK, Region};
use crate::visual::evaluator::{Channel, Clip, Curve, Key, Local, Node, Path, Rig};
use serde_json::{Value, json};

/// Build a 5-node rig with an animated clip `"duck"` (length 1.0s):
/// - node 0: `Hips` at (0, 0.9, 0)
/// - node 1: `Spine` (parent 0) at local (0, 0.35, 0) -> rest world (0, 1.25, 0)
/// - node 2: `Head` (parent 1) at local (0, 0.45, 0) -> rest world (0, 1.70, 0)
///   In clip `"duck"`: at t=0.0 local translation=(0,0.45,0), at t=0.5 local translation=(0.8, 0.05, 0)
///   (so world Head moves from (0, 1.70, 0) at t=0.0 to (0.8, 1.30, 0) at t=0.5),
///   and returns to (0, 0.45, 0) at t=1.0.
/// - node 3: `LeftArm` (parent 1) at local (-0.55, 0.05, 0) -> rest world (-0.55, 1.30, 0)
///   In clip `"duck"`: rotates 90 deg around Z at t=0.5.
/// - node 4: `socket.muzzle` (parent 3, fixed matrix offset (0, 0, -0.3)) -> rigid socket node!
fn animated_rig() -> (Rig, Vec<Key>) {
    let nodes = vec![
        Node {
            name: "Hips".into(),
            parent: None,
            rest: Local {
                translation: [0., 0.9, 0.],
                ..Default::default()
            },
            matrix: None,
        },
        Node {
            name: "Spine".into(),
            parent: Some(0),
            rest: Local {
                translation: [0., 0.35, 0.],
                ..Default::default()
            },
            matrix: None,
        },
        Node {
            name: "Head".into(),
            parent: Some(1),
            rest: Local {
                translation: [0., 0.45, 0.],
                ..Default::default()
            },
            matrix: None,
        },
        Node {
            name: "LeftArm".into(),
            parent: Some(1),
            rest: Local {
                translation: [-0.55, 0.05, 0.],
                ..Default::default()
            },
            matrix: None,
        },
        Node {
            name: "socket.muzzle".into(),
            parent: Some(3),
            rest: Local::default(),
            matrix: Some(glam::Mat4::from_translation(glam::Vec3::new(0., 0., -0.3)).to_cols_array()),
        },
    ];
    let q0 = glam::Quat::IDENTITY.to_array();
    let q90 = glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_2)
        .normalize()
        .to_array();
    let keys = vec![
        // Head translation channel (first=0, count=3)
        Key {
            time: 0.0,
            value: [0., 0.45, 0., 0.],
        },
        Key {
            time: 0.5,
            value: [0.8, 0.05, 0., 0.],
        },
        Key {
            time: 1.0,
            value: [0., 0.45, 0., 0.],
        },
        // LeftArm rotation channel (first=3, count=3)
        Key {
            time: 0.0,
            value: q0,
        },
        Key {
            time: 0.5,
            value: q90,
        },
        Key {
            time: 1.0,
            value: q0,
        },
    ];
    let clips = vec![Clip {
        name: "duck".into(),
        length: 1.0,
        channels: vec![
            Channel {
                node: 2,
                path: Path::Translation,
                curve: Curve::Linear,
                first: 0,
                count: 3,
            },
            Channel {
                node: 3,
                path: Path::Rotation,
                curve: Curve::Linear,
                first: 3,
                count: 3,
            },
        ],
    }];
    let rig = Rig {
        nodes,
        clips,
        ..Default::default()
    };
    rig.validate(&keys).unwrap();
    (rig, keys)
}

fn bound_model_asset(id: &str, rig: &Rig, keys: &[Key]) -> crate::Asset {
    let mut asset = crate::Asset {
        format: "model".into(),
        digest: blake3::hash(id.as_bytes()).to_hex().to_string(),
        license: "CC0".into(),
        author: "test".into(),
        distribute: true,
        bytes: 0,
        source: "test".into(),
        settings: json!({}),
    };
    let mesh = blake3::hash(format!("mesh:{id}").as_bytes()).to_hex();
    let binding = crate::visual::bones::asset::encode(
        &asset,
        mesh.as_str(),
        rig,
        keys,
        None,
    )
    .unwrap();
    asset.settings[crate::visual::bones::asset::FIELD] = binding;
    asset
}

fn sample_hit_region_link(actor: &str, replace_body: bool) -> Link {
    Link {
        actor: actor.into(),
        layer: 4,
        replace_body,
        surface: Some("flesh".into()),
        regions: vec![
            Region {
                name: "head".into(),
                bone: "Head".into(),
                shape: Shape::Sphere { radius: 0.14 },
                offset: [0., 0.08, 0.],
                rotation: IDENTITY,
                inherit_scale: false,
                surface: Some("bone".into()),
                layer: None,
            },
            Region {
                name: "torso".into(),
                bone: "Spine".into(),
                shape: Shape::Capsule {
                    radius: 0.18,
                    half_height: 0.2,
                },
                offset: [0., 0., 0.],
                rotation: IDENTITY,
                inherit_scale: false,
                surface: Some("armor".into()),
                layer: None,
            },
            Region {
                name: "leftArm".into(),
                bone: "LeftArm".into(),
                shape: Shape::Box {
                    half_extents: [0.16, 0.08, 0.08],
                },
                offset: [0., 0., 0.],
                rotation: IDENTITY,
                inherit_scale: false,
                surface: None, // inherits link.surface ("flesh")
                layer: None,
            },
            Region {
                name: "pelvis".into(),
                bone: "Hips".into(),
                shape: Shape::Cylinder {
                    radius: 0.16,
                    half_height: 0.12,
                    center: [0., 0., 0.],
                    axis: [0., 1., 0.],
                },
                offset: [0., 0., 0.],
                rotation: IDENTITY,
                inherit_scale: false,
                surface: None,
                layer: Some(8), // per-region layer override
            },
        ],
    }
}

fn project_with_enemy(
    script: &str,
    hit_regions: Vec<Link>,
    wall_at_z: Option<f32>,
    sdk: bool,
) -> crate::Project {
    let (rig, keys) = animated_rig();
    let asset = bound_model_asset("guard_rig", &rig, &keys);
    let mut entities = vec![
        json!({
            "id": "cam", "name": "Camera",
            "components": {
                "Transform": {"translation": [0, 2, 6]},
                "Camera": {"target": [0, 1, 0], "fov": 52}
            }
        }),
        json!({
            "id": "enemy", "name": "Guard",
            "components": {
                "Transform": {"translation": [0, 0, 0]},
                "Driver": {},
                "Visual": {"kind": "model", "asset": "guard_rig", "clip": "duck", "looping": true},
                "Body": {
                    "kind": "kinematic",
                    "layer": 1,
                    "surface": "cloth",
                    "shape": {"type": "capsule", "radius": 0.45, "halfHeight": 0.65}
                }
            }
        }),
        json!({
            "id": "crate", "name": "Crate",
            "components": {
                "Transform": {"translation": [5, 0.5, 0]},
                "Driver": {},
                "Visual": {"kind": "box", "size": [1, 1, 1]},
                "Body": {
                    "kind": "static",
                    "layer": 1,
                    "surface": "wood",
                    "shape": {"type": "box", "halfExtents": [0.5, 0.5, 0.5]}
                }
            }
        }),
    ];
    if let Some(z) = wall_at_z {
        entities.push(json!({
            "id": "wall", "name": "Wall",
            "components": {
                "Transform": {"translation": [0, 1.5, z]},
                "Body": {
                    "kind": "static",
                    "layer": 1,
                    "surface": "stone",
                    "shape": {"type": "box", "halfExtents": [2.0, 2.0, 0.1]}
                }
            }
        }));
    }
    let mut play = json!({
        "physics": {
            "gravity": [0, 0, 0],
            "hitRegions": hit_regions
        }
    });
    if sdk {
        play["sdk"] = json!({"version": 1});
    }
    let mut project: crate::Project = serde_json::from_value(json!({
        "game": {
            "schema": 1, "scene": "stage", "id": "hitregions", "name": "Hit Regions",
            "seed": 7, "tickLimit": 300, "rules": "logic",
            "environment": {}, "terrain": {"form": "void"},
            "play": play
        },
        "scripts": {"logic": script},
        "scene": {"schema": 1, "scene": "stage", "entities": entities}
    }))
    .unwrap();
    project.assets.insert("guard_rig".into(), asset);
    project
}

fn ray_hr(origin: [f32; 3], direction: [f32; 3], hit_regions: bool) -> PhysicsQuery {
    PhysicsQuery::Ray {
        origin,
        direction,
        distance: 20.,
        filter: QueryFilter {
            terrain: false,
            hit_regions,
            ..Default::default()
        },
    }
}

/// The camera of a sequence follows a bone where it is in the tick that is shown.
#[test]
fn a_sequence_looks_at_a_bone_and_keeps_it_in_focus() {
    let script = "return {step(f){const out={actors:{enemy:{translation:[f.tick*0.02,0,0]}}};if(f.tick===1)out.sequence={play:'face'};return out}}";
    let mut project = project_with_enemy(script, vec![], None, false);
    let shot = |rig: serde_json::Value| {
        json!({"version": 1, "fps": [60, 1],
            "bindings": {"face": {"entity": "enemy", "rig": rig, "offset": [0, 0.08, 0.1]}},
            "shots": [{"id": "close", "range": [0, 60], "follow": "enemy", "lookAt": "face", "focusOn": "face",
                "tracks": {"eye": [0.3, 1.7, 1.2], "aperture": 1.4}}]})
    };
    let sequences = |p: &mut crate::Project, rig: serde_json::Value| {
        p.game.play.as_mut().unwrap().sequences.insert("face".into(), shot(rig));
    };
    for (rig, says) in [
        (json!({"node": "Nose"}), "the model of enemy has no bone Nose"),
        (json!({"socket": "hat"}), "the model of enemy has no bone socket.hat"),
        (json!({"role": "head"}), "the model of enemy has no bone role head"),
        (json!({"part": "Visual.parts.0", "node": "Head"}), "only a film finds the bones of the part Visual.parts.0"),
    ] {
        sequences(&mut project, rig);
        let e = project.validate().unwrap_err();
        assert!(e.contains(&format!("binding face: {says}")), "{e}");
    }
    // A socket is a bone with a name of its own, and a prepared model knows the roles of its bones.
    let asset = project.by_id("enemy").unwrap().components.visual.as_ref().unwrap().asset.clone().unwrap();
    project.assets.get_mut(&asset).unwrap().settings["character"] = json!({"skeleton": {"roles": {"head": 2}}});
    let places = [json!({"socket": "muzzle"}), json!({"role": "head", "part": "Visual"})].map(|rig| {
        sequences(&mut project, rig);
        project.validate().unwrap();
        let mut run = crate::Run::new(&project, &crate::cook_rules(script).unwrap(), 7, 0).unwrap();
        run.advance(30).unwrap();
        let play = run.state.play.as_ref().unwrap();
        let bone = |name: &str| play.query_bone(run.nav.stage.as_deref().unwrap(), 30, "enemy", name).unwrap().unwrap().matrix;
        let at = ["socket.muzzle", "Head"].map(|n| glam::Mat4::from_cols_array(&bone(n)).transform_point3(glam::vec3(0., 0.08, 0.1)));
        (glam::Vec3::from(play.camera.target), at)
    });
    assert!(places[0].0.distance(places[0].1[0]) < 1e-4 && places[1].0.distance(places[1].1[1]) < 1e-4, "{places:?}");
    sequences(&mut project, json!({"node": "Head"}));
    project.validate().unwrap();
    let mut run = crate::Run::new(&project, &crate::cook_rules(script).unwrap(), 7, 0).unwrap();
    let mut lowest = f32::MAX;
    for tick in 1..=50 {
        run.step().unwrap();
        if tick < 2 {
            continue;
        }
        let play = run.state.play.as_ref().unwrap();
        let stage = run.nav.stage.as_deref().unwrap();
        let head = play.query_bone(stage, tick, "enemy", "Head").unwrap().unwrap();
        let face = glam::Mat4::from_cols_array(&head.matrix).transform_point3(glam::vec3(0., 0.08, 0.1));
        let (eye, target) = (glam::Vec3::from(play.camera.eye), glam::Vec3::from(play.camera.target));
        assert!(target.distance(face) < 1e-4, "tick {tick}: {target} instead of {face}");
        assert!((eye.x - tick as f32 * 0.02 - 0.3).abs() < 1e-4);
        let focus = play.camera.optics.unwrap().focus_meters;
        assert!((focus - eye.distance(face)).abs() < 1e-3, "tick {tick}: {focus}");
        lowest = lowest.min(target.y);
    }
    assert!(lowest < 1.45, "the head ducks: {lowest}");
}
/// The pose of a shot lies over the script's animation while the shot is on screen, wherever bones
/// are asked for, and leaves nothing behind.
#[test]
fn a_shot_poses_an_actor_and_gives_it_back() {
    use glam::{Mat4, Quat, Vec3};
    let script = "return {step(f){const out={state:{seen:JSON.stringify(f.actors.enemy)}};if(f.tick===1){out.sequence={play:'wave',skip:true};out.actors={enemy:{animation:{morphs:[],rate:0.5}}}};if(f.tick===40)out.sequence={skip:true};return out}}";
    let turn = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2).to_array();
    let pose = json!({
        "look": [{"node": "role:head", "target": {"keys": [{"frame": 0, "value": [2, 1.7, 4]}, {"frame": 20, "value": [-2, 1.7, 4]}]}, "limit": 3}],
        "joints": [{"node": "LeftArm", "rotation": turn, "weight": {"keys": [{"frame": 0, "value": 0}, {"frame": 10, "value": 1}]}}]
    });
    let shots = |pose: Option<serde_json::Value>| {
        let camera = json!({"eye": [0, 2, 6], "target": [0, 1, 0]});
        let mut list = json!([
            {"id": "wave", "range": [0, 20], "tracks": camera, "actors": {"enemy": {}}},
            {"id": "rest", "range": [20, 30], "tracks": camera},
            {"id": "again", "range": [30, 90], "tracks": camera, "actors": {"enemy": {}}}
        ]);
        if let Some(pose) = pose {
            list[0]["actors"]["enemy"]["pose"] = pose.clone();
            list[2]["actors"]["enemy"]["pose"] = pose;
            list[2]["actors"]["enemy"]["pose"]["look"][0]["target"] = json!([0, 1.7, 4]);
            list[2]["actors"]["enemy"]["pose"]["joints"][0]["weight"] = json!(1);
        }
        json!({"version": 1, "fps": [60, 1], "shots": list})
    };
    let link = serde_json::from_value::<Link>(json!({"actor": "enemy", "regions": [
        {"name": "hand", "bone": "socket.muzzle", "shape": {"type": "sphere", "radius": 0.1}}]})).unwrap();
    let project = |sequence: serde_json::Value| {
        let mut p = project_with_enemy(script, vec![link.clone()], None, false);
        p.assets.get_mut("guard_rig").unwrap().settings["character"] = json!({"skeleton": {"roles": {"head": 2}}});
        p.game.play.as_mut().unwrap().sequences.insert("wave".into(), sequence);
        p
    };
    let refused = |change: &dyn Fn(&mut serde_json::Value)| {
        let mut bad = pose.clone();
        change(&mut bad);
        project(shots(Some(bad))).validate().unwrap_err()
    };
    for (e, says) in [
        (refused(&|v| v["look"][0]["node"] = json!("Nose")), "shot wave, actor enemy.pose: unknown or ambiguous rig node Nose"),
        (refused(&|v| v["look"][0]["node"] = json!("role:tail")), "unknown prepared role tail"),
        (refused(&|v| v["layers"] = json!([{"clip": "jump"}])), "unknown animation layer clip jump"),
        (refused(&|v| v["joints"][0]["weight"] = json!(2)), "shot wave, actor enemy.pose, frame 0: invalid joint layer"),
        (refused(&|v| v["joints"][0]["node"] = json!("socket.muzzle")), "uses a fixed matrix"),
        (refused(&|v| v["part"] = json!("Visual.parts.0")), "only a film poses the part Visual.parts.0"),
        (refused(&|v| v["joint"] = json!([])), "unknown field `joint`"),
    ] {
        assert!(e.contains(says), "{e}");
    }
    let posed = project(shots(Some(pose.clone())));
    posed.validate().unwrap();
    assert_eq!(crate::cutscene::roles(&posed), ["head".to_string()].into());
    let start = |p: &crate::Project| crate::Run::new(p, &crate::cook_rules(script).unwrap(), 7, 0).unwrap();
    let (mut run, mut plain) = (start(&posed), start(&project(shots(None))));
    let bone = |run: &crate::Run, name: &str| {
        let play = run.state.play.as_ref().unwrap();
        let found = play.query_bone(run.nav.stage.as_deref().unwrap(), run.state.tick, "enemy", name).unwrap().unwrap();
        Mat4::from_cols_array(&found.matrix)
    };
    // Tick 2 shows the first frame.
    for tick in 1..=60_u32 {
        run.step().unwrap();
        plain.step().unwrap();
        let (play, other) = (run.state.play.as_ref().unwrap(), plain.state.play.as_ref().unwrap());
        assert_eq!(play.state, other.state, "tick {tick}: scripts see their own animation");
        let frame = tick as f32 - 2.;
        let on = (2..22).contains(&tick) || (32..41).contains(&tick);
        assert_eq!(play.poses["enemy"].staged.is_some(), on, "tick {tick}");
        let (head, hand) = (bone(&run, "Head"), bone(&run, "socket.muzzle"));
        if !on {
            assert_eq!(play.poses, other.poses, "tick {tick}");
            assert_eq!((head, hand), (bone(&plain, "Head"), bone(&plain, "socket.muzzle")));
        } else {
            let x = if tick < 22 { 2. - 0.2 * frame } else { 0. };
            let at = head.w_axis.truncate();
            let to = (Vec3::new(x, 1.7, 4.) - at).normalize();
            assert!(head.z_axis.truncate().normalize().dot(to) > 0.99999, "tick {tick}: the head looks elsewhere");
            let arm = bone(&run, "LeftArm").to_scale_rotation_translation().1;
            if frame >= 10. {
                assert!(arm.dot(Quat::from_array(turn)).abs() > 0.99999, "tick {tick}: {arm}");
            }
        }
        // What can be hit is where the hand is seen.
        let hits = play.query_hit_regions(run.nav.stage.as_deref().unwrap(), tick, "enemy").unwrap();
        assert!(Vec3::from(hits[0].translation).distance(hand.w_axis.truncate()) < 1e-4, "tick {tick}");
        // Between two ticks the pose is in between, but never across a cut.
        let half = run.state.presentation("enemy", 0.5).unwrap();
        let look = half.animation.as_ref().and_then(|a| a.look.first()).map(|l| l.target[0]);
        assert_eq!(look.is_some(), on, "tick {tick}");
        if (3..22).contains(&tick) {
            assert!((look.unwrap() - (2.1 - 0.2 * frame)).abs() < 1e-4, "tick {tick}");
            let weight = [frame - 1., frame].map(|f| (f * 0.1).min(1.)).iter().sum::<f32>() / 2.;
            assert!((half.staged.unwrap().joints[0].weight - weight).abs() < 1e-5, "tick {tick}");
        }
        if tick == 32 {
            assert_eq!(look, Some(0.));
        }
        // It is state like the rest.
        if tick == 12 {
            let saved = serde_json::to_string(&run.state).unwrap();
            assert!(!serde_json::to_string(&plain.state).unwrap().contains("staged"));
            run.state = serde_json::from_str(&saved).unwrap();
        }
    }
    assert!(run.state.play.as_ref().unwrap().cutscene.is_none());
    // Whoever stands still keeps the pose, and it goes once time goes on.
    let mut run = start(&posed);
    run.advance(10).unwrap();
    let staged = |run: &crate::Run| run.state.play.as_ref().unwrap().poses["enemy"].staged.clone();
    let pose = staged(&run).unwrap();
    for (locks, ticks) in [(json!({"systems": ["scripts"]}), 30), (json!({"systems": ["animation"]}), 30), (json!({"actors": ["enemy"]}), 5)] {
        run.state.play.as_mut().unwrap().locks = Some(serde_json::from_value(locks.clone()).unwrap());
        run.advance(ticks).unwrap();
        assert_eq!(staged(&run).as_ref(), Some(&pose), "{locks}");
    }
    run.state.play.as_mut().unwrap().locks = None;
    run.step().unwrap();
    assert_ne!(staged(&run), Some(pose));
}

#[test]
fn animated_bone_movement_moves_hit_regions_across_ticks_and_caches_per_tick() {
    let script = "return {step(f){return {}}}";
    let link = sample_hit_region_link("enemy", true);
    let project = project_with_enemy(script, vec![link], None, false);
    let mut run = crate::Run::new(&project, &crate::cook_rules(script).unwrap(), 7, 0).unwrap();
    let stage = run.nav.stage.as_deref().unwrap();

    // Tick 0 (t = 0.0s): Head bone is at (0, 1.70, 0); head sphere offset=(0, 0.08, 0) -> center (0, 1.78, 0).
    let play0 = run.state.play.as_ref().unwrap();
    let cache0 = PoseCache::default();
    let fq0 = FrameQueries::default();
    let head0 = crate::physics::animated::query_physics(
        stage,
        &play0.physics,
        &play0.poses,
        0,
        &fq0,
        &cache0,
        &ray_hr([0., 1.78, 3.], [0., 0., -1.], true),
    )
    .unwrap();
    assert_eq!(head0.len(), 1);
    assert_eq!(head0[0].id, "enemy");
    assert_eq!(head0[0].region.as_deref(), Some("head"));
    assert_eq!(head0[0].bone.as_deref(), Some("Head"));
    assert_eq!(head0[0].surface.as_deref(), Some("bone"));
    near(head0[0].point[1], 1.78, 1e-4);
    near(head0[0].point[2], 0.14, 1e-4);
    assert!(head0[0].valid());

    // Firing 19 more rays + bone + hitRegions queries on the same tick uses the PoseCache (1 evaluation total!).
    for i in 0..19 {
        let y = 1.70 + (i as f32) * 0.004;
        let _ = crate::physics::animated::query_physics(
            stage,
            &play0.physics,
            &play0.poses,
            0,
            &fq0,
            &cache0,
            &ray_hr([0., y, 3.], [0., 0., -1.], true),
        )
        .unwrap();
    }
    let bone0 = crate::physics::animated::query_bone(
        stage,
        &play0.physics,
        &play0.poses,
        0,
        &cache0,
        "enemy",
        "Head",
    )
    .unwrap()
    .expect("Head bone");
    near(bone0.translation[0], 0.0, 1e-4);
    near(bone0.translation[1], 1.70, 1e-4);
    assert!(bone0.visible);
    assert!(!bone0.socket);
    let muzzle0 = crate::physics::animated::query_bone(
        stage,
        &play0.physics,
        &play0.poses,
        0,
        &cache0,
        "enemy",
        "socket.muzzle",
    )
    .unwrap()
    .expect("socket.muzzle");
    assert!(muzzle0.socket);
    assert!(muzzle0.visible);
    near(muzzle0.translation[0], -0.55, 1e-4);
    near(muzzle0.translation[1], 1.30, 1e-4);
    near(muzzle0.translation[2], -0.30, 1e-4);
    let zones0 = crate::physics::animated::query_hit_regions(
        stage,
        &play0.physics,
        &play0.poses,
        0,
        &cache0,
        "enemy",
    )
    .unwrap();
    assert_eq!(zones0.len(), 4);
    assert_eq!(
        cache0.evaluations(),
        1,
        "20 rays + 2 bone queries + hitRegions on one tick must evaluate skeleton exactly once"
    );

    // Advance 30 ticks (t = 0.5s): Head bone moved to (0.80, 1.30, 0), so head sphere center is (0.80, 1.38, 0)!
    run.advance(30).unwrap();
    let play30 = run.state.play.as_ref().unwrap();
    let stage = run.nav.stage.as_deref().unwrap();
    let miss_old = play30
        .query_physics(stage, 30, &ray_hr([0., 1.78, 3.], [0., 0., -1.], true))
        .unwrap();
    assert!(
        miss_old.is_empty(),
        "old upright head position must miss once animated head ducks away; got {miss_old:?}"
    );
    let hit_new = play30
        .query_physics(stage, 30, &ray_hr([0.8, 1.38, 3.], [0., 0., -1.], true))
        .unwrap();
    assert_eq!(hit_new.len(), 1);
    assert_eq!(hit_new[0].id, "enemy");
    assert_eq!(hit_new[0].region.as_deref(), Some("head"));
    assert_eq!(hit_new[0].bone.as_deref(), Some("Head"));
    assert_eq!(hit_new[0].surface.as_deref(), Some("bone"));
    near(hit_new[0].point[0], 0.8, 1e-4);
    near(hit_new[0].point[1], 1.38, 1e-4);

    let bone30 = play30
        .query_bone(stage, 30, "enemy", "Head")
        .unwrap()
        .expect("Head at tick 30");
    near(bone30.translation[0], 0.8, 1e-4);
    near(bone30.translation[1], 1.30, 1e-4);

    // LeftArm rotated 90 deg around Z at t=0.5s: its box halfExtents [0.16, 0.08, 0.08]
    // now spans taller along Y (0.16) and narrower along X (0.08)!
    let arm_top = play30
        .query_physics(stage, 30, &ray_hr([-0.55, 1.43, 3.], [0., 0., -1.], true))
        .unwrap();
    assert_eq!(arm_top.len(), 1);
    assert_eq!(arm_top[0].region.as_deref(), Some("leftArm"));
    assert_eq!(arm_top[0].bone.as_deref(), Some("LeftArm"));
    assert_eq!(arm_top[0].surface.as_deref(), Some("flesh"));
}

#[test]
fn regions_surfaces_replace_body_wall_occlusion_and_layers() {
    let script = "return {step(f){return {}}}";
    let mut link = sample_hit_region_link("enemy", true);
    // Also add a second link with no link.surface to test fallback to Body.surface ("wood") via root bone!
    let crate_link = Link {
        actor: "crate".into(),
        layer: 4,
        replace_body: true,
        surface: None,
        regions: vec![Region {
            name: "lid".into(),
            bone: "root".into(),
            shape: Shape::Box {
                half_extents: [0.45, 0.1, 0.45],
            },
            offset: [0., 0.45, 0.],
            rotation: IDENTITY,
            inherit_scale: false,
            surface: None, // falls back to crate's Body.surface ("wood")
            layer: None,
        }],
    };
    link.replace_body = true;

    // 1. Without wall: test head, torso, leftArm, pelvis (cylinder, layer 8), gap skip, and crate root fallback.
    let project = project_with_enemy(script, vec![link.clone(), crate_link], None, false);
    let run = crate::Run::new(&project, &crate::cook_rules(script).unwrap(), 7, 0).unwrap();
    let play = run.state.play.as_ref().unwrap();
    let stage = run.nav.stage.as_deref().unwrap();

    // Head -> surface "bone"
    let h = play
        .query_physics(stage, 0, &ray_hr([0., 1.78, 3.], [0., 0., -1.], true))
        .unwrap();
    assert_eq!((h[0].region.as_deref(), h[0].bone.as_deref(), h[0].surface.as_deref()), (Some("head"), Some("Head"), Some("bone")));

    // Torso -> surface "armor"
    let t = play
        .query_physics(stage, 0, &ray_hr([0., 1.25, 3.], [0., 0., -1.], true))
        .unwrap();
    assert_eq!((t[0].region.as_deref(), t[0].bone.as_deref(), t[0].surface.as_deref()), (Some("torso"), Some("Spine"), Some("armor")));

    // LeftArm -> inherits link.surface "flesh"
    let a = play
        .query_physics(stage, 0, &ray_hr([-0.55, 1.30, 3.], [0., 0., -1.], true))
        .unwrap();
    assert_eq!((a[0].region.as_deref(), a[0].bone.as_deref(), a[0].surface.as_deref()), (Some("leftArm"), Some("LeftArm"), Some("flesh")));

    // Pelvis cylinder has layer override 8: missed by mask=4, hit by mask=8!
    let pelvis_mask4 = play
        .query_physics(
            stage,
            0,
            &PhysicsQuery::Ray {
                origin: [0., 0.90, 3.],
                direction: [0., 0., -1.],
                distance: 10.,
                filter: QueryFilter {
                    terrain: false,
                    hit_regions: true,
                    mask: 4,
                    ..Default::default()
                },
            },
        )
        .unwrap();
    assert!(pelvis_mask4.iter().all(|hit| hit.region.as_deref() != Some("pelvis")));
    let pelvis_mask8 = play
        .query_physics(
            stage,
            0,
            &PhysicsQuery::Ray {
                origin: [0., 0.90, 3.],
                direction: [0., 0., -1.],
                distance: 10.,
                filter: QueryFilter {
                    terrain: false,
                    hit_regions: true,
                    mask: 8,
                    ..Default::default()
                },
            },
        )
        .unwrap();
    assert_eq!(pelvis_mask8.len(), 1);
    assert_eq!(pelvis_mask8[0].region.as_deref(), Some("pelvis"));
    assert_eq!(pelvis_mask8[0].bone.as_deref(), Some("Hips"));
    assert_eq!(pelvis_mask8[0].surface.as_deref(), Some("flesh"));

    // Coarse movement capsule spans radius 0.45 around (0, 0, 0) up to y=1.10 (halfHeight=0.65 + radius=0.45).
    // At x=0.38, y=0.60, the coarse capsule is present, while no hit region exists there!
    // With hitRegions:true and replaceBody:true -> MISSES the coarse capsule!
    let gap_hr = play
        .query_physics(stage, 0, &ray_hr([0.38, 0.60, 3.], [0., 0., -1.], true))
        .unwrap();
    assert!(gap_hr.is_empty(), "replaceBody:true must skip coarse capsule; got {gap_hr:?}");
    // With hitRegions:false (default) -> HITS the coarse capsule with Body.surface ("cloth") and no region/bone!
    let gap_body = play
        .query_physics(stage, 0, &ray_hr([0.38, 0.60, 3.], [0., 0., -1.], false))
        .unwrap();
    assert_eq!(gap_body.len(), 1);
    assert_eq!(gap_body[0].id, "enemy");
    assert_eq!(gap_body[0].region, None);
    assert_eq!(gap_body[0].bone, None);
    assert_eq!(gap_body[0].surface.as_deref(), Some("cloth"));

    // Unbound actor ("crate") with bone="root" inherits Body.surface ("wood")!
    let lid = play
        .query_physics(stage, 0, &ray_hr([5., 0.95, 3.], [0., 0., -1.], true))
        .unwrap();
    assert_eq!(lid.len(), 1);
    assert_eq!(lid[0].id, "crate");
    assert_eq!(lid[0].region.as_deref(), Some("lid"));
    assert_eq!(lid[0].bone.as_deref(), Some("root"));
    assert_eq!(lid[0].surface.as_deref(), Some("wood"));

    // filter.ignore excludes both body and hit regions of "enemy".
    let ignored = play
        .query_physics(
            stage,
            0,
            &PhysicsQuery::Ray {
                origin: [0., 1.78, 3.],
                direction: [0., 0., -1.],
                distance: 10.,
                filter: QueryFilter {
                    terrain: false,
                    hit_regions: true,
                    ignore: Some("enemy".into()),
                    ..Default::default()
                },
            },
        )
        .unwrap();
    assert!(ignored.is_empty());

    // 2. Solid wall in front (z = 1.5) occludes the headshot even when replaceBody:true!
    let walled = project_with_enemy(script, vec![link], Some(1.5), false);
    let run_w = crate::Run::new(&walled, &crate::cook_rules(script).unwrap(), 7, 0).unwrap();
    let play_w = run_w.state.play.as_ref().unwrap();
    let stage_w = run_w.nav.stage.as_deref().unwrap();
    let blocked = play_w
        .query_physics(
            stage_w,
            0,
            &PhysicsQuery::Ray {
                origin: [0., 1.78, 3.],
                direction: [0., 0., -1.],
                distance: 10.,
                filter: QueryFilter {
                    terrain: false,
                    hit_regions: true,
                    limit: 1,
                    ..Default::default()
                },
            },
        )
        .unwrap();
    assert_eq!(blocked.len(), 1);
    assert_eq!(blocked[0].id, "wall");
    assert_eq!(blocked[0].surface.as_deref(), Some("stone"));
    assert_eq!(blocked[0].region, None);
    assert_eq!(blocked[0].bone, None);

    // Piercing shot (limit: 4) hits wall first, then enemy's head behind it!
    let pierce = play_w
        .query_physics(stage_w, 0, &ray_hr([0., 1.78, 3.], [0., 0., -1.], true))
        .unwrap();
    assert_eq!(pierce.len(), 2);
    assert_eq!(pierce[0].id, "wall");
    assert_eq!(pierce[1].id, "enemy");
    assert_eq!(pierce[1].region.as_deref(), Some("head"));
}

#[test]
fn sweep_overlap_and_visibility_filtering_against_hit_regions() {
    let script = r#"return {step(f){
        if(f.tick===2) return {actors:{enemy:{visible:false}}}
        if(f.tick===3) return {actors:{enemy:{visible:true, enabled:false}}}
        return {}
    }}"#;
    let project = project_with_enemy(script, vec![sample_hit_region_link("enemy", true)], None, false);
    let mut run = crate::Run::new(&project, &crate::cook_rules(script).unwrap(), 7, 0).unwrap();
    let stage = run.nav.stage.as_deref().unwrap();
    let play = run.state.play.as_ref().unwrap();

    // Sphere sweep hitting head (hitRegions: true) vs missing when hitRegions: false (above coarse capsule y=1.10).
    let sweep = |hr| PhysicsQuery::Sweep {
        shape: Shape::Sphere { radius: 0.08 },
        translation: [0., 1.78, 3.],
        rotation: IDENTITY,
        displacement: [0., 0., -6.],
        filter: QueryFilter {
            terrain: false,
            hit_regions: hr,
            ..Default::default()
        },
    };
    let sw_hr = play.query_physics(stage, 0, &sweep(true)).unwrap();
    assert_eq!(sw_hr.len(), 1);
    assert_eq!(sw_hr[0].region.as_deref(), Some("head"));
    assert_eq!(sw_hr[0].bone.as_deref(), Some("Head"));
    assert_eq!(sw_hr[0].surface.as_deref(), Some("bone"));
    near(sw_hr[0].distance, 3.0 - 0.14 - 0.08, 1e-3);
    assert!(play.query_physics(stage, 0, &sweep(false)).unwrap().is_empty());

    // Overlap sphere enclosing head, torso, leftArm, and pelvis returns all 4 hit regions in deterministic order!
    let overlap = |hr| PhysicsQuery::Overlap {
        shape: Shape::Sphere { radius: 1.5 },
        translation: [0., 1.3, 0.],
        rotation: IDENTITY,
        filter: QueryFilter {
            terrain: false,
            hit_regions: hr,
            ..Default::default()
        },
    };
    let ov_hr = play.query_physics(stage, 0, &overlap(true)).unwrap();
    assert_eq!(ov_hr.len(), 4, "expected all 4 hit regions; got {ov_hr:?}");
    let names: Vec<&str> = ov_hr
        .iter()
        .map(|h| h.region.as_deref().unwrap())
        .collect();
    assert!(names.contains(&"head") && names.contains(&"torso") && names.contains(&"leftArm") && names.contains(&"pelvis"));
    // Without hitRegions, overlap returns only the single coarse body.
    let ov_body = play.query_physics(stage, 0, &overlap(false)).unwrap();
    assert_eq!(ov_body.len(), 1);
    assert_eq!(ov_body[0].id, "enemy");
    assert_eq!(ov_body[0].region, None);

    // Tick 2 hides enemy (visible: false) -> excluded from hitRegions queries, bone reports visible:false.
    run.advance(2).unwrap();
    let play2 = run.state.play.as_ref().unwrap();
    let stage = run.nav.stage.as_deref().unwrap();
    assert!(play2.query_physics(stage, 2, &overlap(true)).unwrap().is_empty());
    let hidden_bone = play2.query_bone(stage, 2, "enemy", "Head").unwrap().unwrap();
    assert!(!hidden_bone.visible);

    // Tick 3 makes visible: true, enabled: false -> disabled body still excludes hit regions & bone.visible == false!
    run.advance(1).unwrap();
    let play3 = run.state.play.as_ref().unwrap();
    let stage = run.nav.stage.as_deref().unwrap();
    assert!(play3.query_physics(stage, 3, &overlap(true)).unwrap().is_empty());
    let disabled_bone = play3.query_bone(stage, 3, "enemy", "Head").unwrap().unwrap();
    assert!(!disabled_bone.visible);
}

#[test]
fn psychoscript_sdk_scene_deferred_queries_and_replay_determinism() {
    let script = r#"
function step(f) {
  const [shotOld, shotNew, headBone, muzzle, missingBone, unboundBone, zones, emptyZones] = f.scene([
    {type:"ray", origin:[0, 1.78, 3], direction:[0, 0, -1], distance:10, filter:{terrain:false, hitRegions:true}},
    {type:"ray", origin:[0.8, 1.38, 3], direction:[0, 0, -1], distance:10, filter:{terrain:false, hitRegions:true}},
    {type:"bone", actor:f.ref("enemy"), bone:"Head"},
    {type:"bone", actor:"enemy", bone:"socket.muzzle"},
    {type:"bone", actor:"enemy", bone:"NoSuchBone"},
    {type:"bone", actor:"crate", bone:"Head"},
    {type:"hitRegions", actor:f.ref("enemy")},
    {type:"hitRegions", actor:"crate"}
  ])
  if (f.tick === 1) {
    f.request("reqShot", {type:"ray", origin:[0, 1.78, 3], direction:[0, 0, -1], distance:10, filter:{terrain:false, hitRegions:true}})
    f.request("reqBone", {type:"bone", actor:"enemy", bone:"Head"})
    f.request("reqZones", {type:"hitRegions", actor:"enemy"})
  }
  return {
    queries: {
      worldShot: {type:"ray", origin:[0, 1.25, 3], direction:[0, 0, -1], distance:10, filter:{terrain:false, hitRegions:true}},
      worldBone: {type:"bone", actor:"enemy", bone:"Head"},
      worldZones: {type:"hitRegions", actor:"enemy"}
    },
    state: {
      tick: f.tick,
      oldHit: shotOld.length ? {id: shotOld[0].id, region: shotOld[0].region, bone: shotOld[0].bone, surface: shotOld[0].surface} : null,
      newHit: shotNew.length ? {id: shotNew[0].id, region: shotNew[0].region, bone: shotNew[0].bone, surface: shotNew[0].surface} : null,
      headPos: headBone ? headBone.translation : null,
      headVisible: headBone ? headBone.visible : null,
      muzzleSocket: muzzle ? muzzle.socket : null,
      muzzleMatLen: muzzle ? muzzle.matrix.length : 0,
      missingBone,
      unboundBone,
      zoneCount: zones.length,
      headZoneY: zones.find(z => z.name === "head")?.translation[1] ?? null,
      emptyZonesLen: emptyZones.length,
      reqShotRegion: f.results.reqShot?.[0]?.region ?? null,
      reqBoneY: f.results.reqBone?.translation?.[1] ?? null,
      reqZonesLen: f.results.reqZones?.length ?? 0,
      worldShotRegion: f.hits.worldShot?.[0]?.region ?? null,
      worldBoneY: f.hits.worldBone?.translation?.[1] ?? null,
      worldZonesLen: f.hits.worldZones?.length ?? 0
    }
  }
}
return {step}
"#;
    let project = project_with_enemy(script, vec![sample_hit_region_link("enemy", true)], None, true);
    let linked = crate::sdk::link(&project, script).unwrap();
    let mut run = crate::Run::new(&project, &crate::cook_rules(&linked).unwrap(), 7, 0).unwrap();

    // Tick 1 (committed pose at t=0.0s): upright Head hits old spot, misses new spot!
    run.advance(1).unwrap();
    let s1 = run.state.play.as_ref().unwrap().state.clone();
    assert_eq!(s1["oldHit"], json!({"id": "enemy", "region": "head", "bone": "Head", "surface": "bone"}));
    assert!(s1["newHit"].is_null());
    near(s1["headPos"][1].as_f64().unwrap() as f32, 1.70, 1e-4);
    assert_eq!(s1["headVisible"], true);
    assert_eq!(s1["muzzleSocket"], true);
    assert_eq!(s1["muzzleMatLen"], 16);
    assert!(s1["missingBone"].is_null());
    assert!(s1["unboundBone"].is_null());
    assert_eq!(s1["zoneCount"], 4);
    near(s1["headZoneY"].as_f64().unwrap() as f32, 1.78, 1e-4);
    assert_eq!(s1["emptyZonesLen"], 0);

    // Tick 2: deferred f.request results and world f.hits arrive!
    run.advance(1).unwrap();
    let s2 = run.state.play.as_ref().unwrap().state.clone();
    assert_eq!(s2["reqShotRegion"], "head");
    near(s2["reqBoneY"].as_f64().unwrap() as f32, 1.70, 1e-4);
    assert_eq!(s2["reqZonesLen"], 4);
    assert_eq!(s2["worldShotRegion"], "torso");
    near(s2["worldBoneY"].as_f64().unwrap() as f32, 1.70, 1e-4);
    assert_eq!(s2["worldZonesLen"], 4);

    // Advance to tick 31 (committed pose at t=30/60=0.5s): Head ducked to (0.8, 1.30, 0)!
    run.advance(29).unwrap();
    let s31 = run.state.play.as_ref().unwrap().state.clone();
    assert!(s31["oldHit"].is_null());
    assert_eq!(s31["newHit"], json!({"id": "enemy", "region": "head", "bone": "Head", "surface": "bone"}));
    near(s31["headPos"][0].as_f64().unwrap() as f32, 0.80, 1e-4);
    near(s31["headPos"][1].as_f64().unwrap() as f32, 1.30, 1e-4);
    near(s31["headZoneY"].as_f64().unwrap() as f32, 1.38, 1e-4);

    // Determinism: seek, restore, and fresh run match digests bit-for-bit!
    let digest = run.state.digest();
    let saved = run.recording();
    run.seek(5).unwrap();
    run.advance(26).unwrap();
    assert_eq!(run.state.digest(), digest);
    run.restore(&saved).unwrap();
    assert_eq!(run.state.digest(), digest);
    let mut fresh = crate::Run::new(&project, &crate::cook_rules(&linked).unwrap(), 7, 0).unwrap();
    fresh.advance(31).unwrap();
    assert_eq!(fresh.state.digest(), digest);
}

#[test]
fn sdk_behavior_permissions_allow_bone_with_transform_and_require_body_for_hit_regions() {
    let world_src = "return {step(f){return {}}}";
    let bone_beh = r#"return {onTick(c){
        const b = c.scene({type:"bone", actor:"enemy", bone:"Head"})
        if (!b || !b.visible) throw new Error("missing bone")
        c.state.y = b.translation[1]
    }}"#;
    let hr_beh = r#"return {onTick(c){
        c.scene({type:"hitRegions", actor:"enemy"})
    }}"#;

    let make = |beh_src: &str, read: Value| {
        let mut p = project_with_enemy(world_src, vec![sample_hit_region_link("enemy", true)], None, true);
        p.scripts.insert("beh".into(), beh_src.into());
        let play = p.game.play.as_mut().unwrap();
        play.sdk = Some(serde_json::from_value(json!({
            "version": 1,
            "behaviors": {
                "probe": {
                    "script": "beh",
                    "read": read,
                    "write": [],
                    "state": {"type": "object", "properties": {"y": {"type": "number"}}}
                }
            }
        })).unwrap());
        let enemy = p.scene.entities.iter_mut().find(|e| e.id == "enemy").unwrap();
        enemy.components.driver.as_mut().unwrap().bindings.insert(
            "p".into(),
            serde_json::from_value(json!({"module": "probe"})).unwrap(),
        );
        p
    };

    // Transform-only behavior can read `{ type: "bone" }` without Body read permission!
    let p_ok = make(bone_beh, json!(["Transform"]));
    let linked_ok = crate::sdk::link(&p_ok, world_src).unwrap();
    let mut r_ok = crate::Run::new(&p_ok, &crate::cook_rules(&linked_ok).unwrap(), 7, 0).unwrap();
    r_ok.advance(1).unwrap();
    let y = r_ok.state.play.as_ref().unwrap().sdk.as_ref().unwrap().members["enemy"].bindings["p"].state["y"]
        .as_f64()
        .unwrap() as f32;
    near(y, 1.70, 1e-4);

    // Transform-only behavior calling `{ type: "hitRegions" }` fails requiring Body read access!
    let p_err = make(hr_beh, json!(["Transform"]));
    let linked_err = crate::sdk::link(&p_err, world_src).unwrap();
    let mut r_err = crate::Run::new(&p_err, &crate::cook_rules(&linked_err).unwrap(), 7, 0).unwrap();
    let err = r_err.advance(1).unwrap_err();
    assert!(err.contains("Body read"), "expected Body read error, got: {err}");
}

#[test]
fn replace_body_false_returns_both_body_and_hit_regions_and_update_stream_refreshes_models() {
    let script = "return {step(f){return {}}}";
    let link = sample_hit_region_link("enemy", false);
    let project = project_with_enemy(script, vec![link], None, false);
    let run = crate::Run::new(&project, &crate::cook_rules(script).unwrap(), 7, 0).unwrap();
    let play = run.state.play.as_ref().unwrap();
    let stage = run.nav.stage.as_deref().unwrap();

    // At y = 0.90, the coarse movement capsule (r=0.45), pelvis cylinder (r=0.16),
    // and bottom cap of the torso capsule (center 1.25, bottom 0.87) all overlap in Z.
    // With replaceBody: false and mask covering all layers, all three are returned in exact distance order!
    let both = play
        .query_physics(stage, 0, &ray_hr([0., 0.90, 3.], [0., 0., -1.], true))
        .unwrap();
    assert_eq!(both.len(), 3, "expected coarse body + pelvis + torso cap; got {both:?}");
    assert_eq!(both[0].id, "enemy");
    assert_eq!(both[0].region, None);
    assert_eq!(both[0].surface.as_deref(), Some("cloth"));
    assert_eq!(both[1].id, "enemy");
    assert_eq!(both[1].region.as_deref(), Some("pelvis"));
    assert_eq!(both[1].bone.as_deref(), Some("Hips"));
    assert_eq!(both[1].surface.as_deref(), Some("flesh"));
    assert_eq!(both[2].id, "enemy");
    assert_eq!(both[2].region.as_deref(), Some("torso"));
    assert_eq!(both[2].bone.as_deref(), Some("Spine"));
    assert_eq!(both[2].surface.as_deref(), Some("armor"));
    assert!(both[0].distance < both[1].distance && both[1].distance < both[2].distance);

    // Masking to layer 8 isolates ONLY the pelvis hit region even when replaceBody is false.
    let only_hr = play
        .query_physics(
            stage,
            0,
            &PhysicsQuery::Ray {
                origin: [0., 0.90, 3.],
                direction: [0., 0., -1.],
                distance: 10.,
                filter: QueryFilter {
                    terrain: false,
                    hit_regions: true,
                    mask: 8,
                    ..Default::default()
                },
            },
        )
        .unwrap();
    assert_eq!(only_hr.len(), 1);
    assert_eq!(only_hr[0].region.as_deref(), Some("pelvis"));

    // Stage::follow_stream preserves/refreshes animated models cleanly across streamed region swaps.
    let streamed = stage.follow_stream(&project, &project, Ok(None));
    let head = play
        .query_physics(&streamed, 0, &ray_hr([0., 1.78, 3.], [0., 0., -1.], true))
        .unwrap();
    assert_eq!(head.len(), 1);
    assert_eq!(head[0].region.as_deref(), Some("head"));
    let bone = play.query_bone(&streamed, 0, "enemy", "Head").unwrap().unwrap();
    near(bone.translation[1], 1.70, 1e-4);
}

#[test]
fn hit_region_validation_checkpoint_canonicalization_and_stage_errors() {
    // 1. Valid config round-trips cleanly and canonicalizes -0.0 floats.
    let mut link = sample_hit_region_link("enemy", true);
    link.regions[0].offset = [-0.0, 0.08, -0.0];
    link.regions[0].rotation = [-0.0, -0.0, -0.0, 1.0];
    link.regions[1].shape = Shape::Capsule {
        radius: 0.18,
        half_height: -0.0,
    };
    link.regions[3].shape = Shape::Cylinder {
        radius: 0.16,
        half_height: 0.12,
        center: [-0.0, -0.0, -0.0],
        axis: [-0.0, 1.0, -0.0],
    };
    let w = Physics::new(PhysicsConfig {
        hit_regions: vec![link.clone()],
        ..Default::default()
    })
    .unwrap();
    let restored: Physics = serde_json::from_slice(&serde_json::to_vec(&w).unwrap()).unwrap();
    assert_eq!(restored, w);
    let r0 = &restored.config().hit_regions[0].regions[0];
    assert_eq!(r0.offset[0].to_bits(), 0.0f32.to_bits());
    assert_eq!(r0.rotation[0].to_bits(), 0.0f32.to_bits());
    if let Shape::Capsule { half_height, .. } = restored.config().hit_regions[0].regions[1].shape {
        assert_eq!(half_height.to_bits(), 0.0f32.to_bits());
    } else {
        panic!("expected capsule");
    }
    if let Shape::Cylinder { center, axis, .. } = restored.config().hit_regions[0].regions[3].shape {
        assert_eq!(center[0].to_bits(), 0.0f32.to_bits());
        assert_eq!(axis[0].to_bits(), 0.0f32.to_bits());
    } else {
        panic!("expected cylinder");
    }

    // 2. Backwards compatibility: omitted fields stay absent from JSON.
    let default_cfg_json = serde_json::to_string(&PhysicsConfig::default()).unwrap();
    assert!(!default_cfg_json.contains("hitRegions"));
    let default_filter_json = serde_json::to_string(&QueryFilter::default()).unwrap();
    assert!(!default_filter_json.contains("hitRegions"));
    let legacy_filter: QueryFilter = serde_json::from_str(r#"{"mask":3,"limit":4}"#).unwrap();
    assert!(!legacy_filter.hit_regions);

    // 3. Config validation rejects malformed links and regions.
    let check_err = |cfg: PhysicsConfig, label: &str| {
        assert!(cfg.validate().is_err(), "expected validation failure for {label}");
    };
    // Invalid actor ID
    let mut bad = link.clone();
    bad.actor = "bad actor!".into();
    check_err(PhysicsConfig { hit_regions: vec![bad], ..Default::default() }, "invalid actor");
    // Duplicate actor link
    check_err(
        PhysicsConfig { hit_regions: vec![link.clone(), link.clone()], ..Default::default() },
        "duplicate actor",
    );
    // Zero link layer
    let mut bad = link.clone();
    bad.layer = 0;
    check_err(PhysicsConfig { hit_regions: vec![bad], ..Default::default() }, "zero layer");
    // Invalid link surface
    let mut bad = link.clone();
    bad.surface = Some("bad/surface".into());
    check_err(PhysicsConfig { hit_regions: vec![bad], ..Default::default() }, "invalid link surface");
    // Empty regions
    let mut bad = link.clone();
    bad.regions.clear();
    check_err(PhysicsConfig { hit_regions: vec![bad], ..Default::default() }, "empty regions");
    // Too many regions (> 64)
    let mut bad = link.clone();
    bad.regions = (0..=MAX_REGIONS_PER_LINK)
        .map(|i| Region {
            name: format!("r{i}"),
            bone: "Head".into(),
            shape: Shape::Sphere { radius: 0.1 },
            offset: [0.; 3],
            rotation: IDENTITY,
            inherit_scale: false,
            surface: None,
            layer: None,
        })
        .collect();
    check_err(PhysicsConfig { hit_regions: vec![bad], ..Default::default() }, ">64 regions");
    // Too many links (> 256)
    let too_many = (0..=MAX_HIT_REGION_LINKS)
        .map(|i| Link {
            actor: format!("a{i}"),
            ..link.clone()
        })
        .collect();
    check_err(PhysicsConfig { hit_regions: too_many, ..Default::default() }, ">256 links");
    // Duplicate region name
    let mut bad = link.clone();
    bad.regions[1].name = bad.regions[0].name.clone();
    check_err(PhysicsConfig { hit_regions: vec![bad], ..Default::default() }, "duplicate region name");
    // Invalid region name
    let mut bad = link.clone();
    bad.regions[0].name = "-invalid".into();
    check_err(PhysicsConfig { hit_regions: vec![bad], ..Default::default() }, "invalid region name");
    // Empty / whitespace bone name or > 512 bytes
    for bad_bone in ["", "   ", &"b".repeat(513)] {
        let mut bad = link.clone();
        bad.regions[0].bone = bad_bone.into();
        check_err(PhysicsConfig { hit_regions: vec![bad], ..Default::default() }, "bad bone");
    }
    // Non-primitive shapes rejected (Mesh, Compound, Convex, Cone)
    let non_primitives = [
        Shape::Mesh {
            vertices: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
            triangles: vec![[0, 1, 2]],
        },
        Shape::Compound {
            parts: vec![Shape::Cylinder {
                radius: 0.1,
                half_height: 0.1,
                center: [0.; 3],
                axis: [0., 1., 0.],
            }],
        },
        Shape::Convex {
            vertices: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            triangles: vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
        },
        Shape::Cone {
            radius: 0.2,
            half_height: 0.3,
            center: [0.; 3],
            axis: [0., 1., 0.],
        },
    ];
    for shape in non_primitives {
        let mut bad = link.clone();
        bad.regions[0].shape = shape;
        check_err(PhysicsConfig { hit_regions: vec![bad], ..Default::default() }, "non-primitive shape");
    }
    // Out-of-bounds offset, non-unit rotation, zero region layer override
    let mut bad = link.clone();
    bad.regions[0].offset = [2000., 0., 0.];
    check_err(PhysicsConfig { hit_regions: vec![bad], ..Default::default() }, "offset out of bounds");
    let mut bad = link.clone();
    bad.regions[0].rotation = [0., 0., 0., 2.];
    check_err(PhysicsConfig { hit_regions: vec![bad], ..Default::default() }, "non-unit rotation");
    let mut bad = link.clone();
    bad.regions[0].layer = Some(0);
    check_err(PhysicsConfig { hit_regions: vec![bad], ..Default::default() }, "zero region layer");
    // Planar mode rejects Cylinder hit regions, accepts Sphere/Box/Capsule
    check_err(
        PhysicsConfig {
            plane: Some(Plane::Xy),
            hit_regions: vec![link.clone()],
            ..Default::default()
        },
        "cylinder in planar mode",
    );
    let mut planar_ok = link.clone();
    planar_ok.regions.pop(); // remove cylinder
    PhysicsConfig {
        plane: Some(Plane::Xy),
        hit_regions: vec![planar_ok],
        ..Default::default()
    }
    .validate()
    .unwrap();

    // 4. Hit::valid rejects unpaired or malformed region/bone fields.
    let valid_hr_hit = Hit {
        id: "enemy".into(),
        sensor: false,
        point: [0.; 3],
        normal: [0., 0., 1.],
        distance: 1.,
        fraction: 0.5,
        penetration: 0.,
        surface: Some("bone".into()),
        triangle: None,
        part: None,
        section: None,
        uv: None,
        region: Some("head".into()),
        bone: Some("Head".into()),
    };
    assert!(valid_hr_hit.valid());
    let mut bad_h = valid_hr_hit.clone();
    bad_h.bone = None;
    assert!(!bad_h.valid());
    let mut bad_h = valid_hr_hit.clone();
    bad_h.region = None;
    assert!(!bad_h.valid());
    let mut bad_h = valid_hr_hit;
    bad_h.region = Some("bad region!".into());
    assert!(!bad_h.valid());

    // 5. Stage/Run startup reports actionable errors for missing rig bone or unbound non-root bone.
    let script = "return {step(f){return {}}}";
    let mut missing_bone = sample_hit_region_link("enemy", true);
    missing_bone.regions[0].bone = "NoSuchBone".into();
    let p_missing = project_with_enemy(script, vec![missing_bone], None, false);
    let err = crate::Run::new(&p_missing, &crate::cook_rules(script).unwrap(), 7, 0)
        .err()
        .expect("missing bone should fail");
    assert!(
        err.contains("hitRegions.enemy") && err.contains("no bone NoSuchBone"),
        "got: {err}"
    );

    let unbound_non_root = Link {
        actor: "crate".into(),
        layer: 1,
        replace_body: true,
        surface: None,
        regions: vec![Region {
            name: "top".into(),
            bone: "Head".into(),
            shape: Shape::Sphere { radius: 0.2 },
            offset: [0.; 3],
            rotation: IDENTITY,
            inherit_scale: false,
            surface: None,
            layer: None,
        }],
    };
    let p_unbound = project_with_enemy(script, vec![unbound_non_root], None, false);
    let err = crate::Run::new(&p_unbound, &crate::cook_rules(script).unwrap(), 7, 0)
        .err()
        .expect("unbound non-root bone should fail");
    assert!(
        err.contains("hitRegions.crate") && err.contains("plugin.animation.bind"),
        "got: {err}"
    );
}

#[test]
fn subtick_action_timestamps_and_interpolated_queries_are_deterministic() {
    // Target box moves from x = 0 to x = 2 in a single tick (120 m/s fast target).
    // At tick 2, firing with subtick = 0.5 evaluates the target at x = 1.0 (midpoint),
    // where a ray at x = 1.0 hits at subtick = 0.5 and misses at subtick = 1.0 (x = 2.0).
    let script = r#"
return {
  step(f) {
    const out = { state: { ...(f.state || {}) } };
    if (f.tick === 1) {
      out.actors = { target: { translation: [2.0, 0.5, 0.0] } };
    }
    if (f.pressed && f.pressed.fire) {
      const st = f.subtick && typeof f.subtick.fire === 'number' ? f.subtick.fire : 1.0;
      out.state.seenSubtick = st;
      out.queries = {
        mid: { type: 'ray', origin: [1.0, 0.5, 3.0], direction: [0, 0, -1], distance: 10, filter: { subtick: st } },
        end: { type: 'ray', origin: [1.0, 0.5, 3.0], direction: [0, 0, -1], distance: 10, filter: { subtick: 1.0 } }
      };
    }
    if (f.tick === 3 && f.hits) {
      out.state.midHits = (f.hits.mid || []).map(h => h.id);
      out.state.endHits = (f.hits.end || []).map(h => h.id);
    }
    return out;
  }
}
"#;
    let mut p = crate::fixtures::example();
    p.game.play = Some(crate::Play::default());
    p.game.terrain = Some(crate::Terrain::default());
    p.kits.clear();
    p.game.requirements.clear();
    p.scene = serde_json::from_value(json!({
        "schema": 1,
        "scene": p.game.scene,
        "entities": [
            {"id":"camera","name":"Cam","components":{"Transform":{"translation":[0,2,6]},"Camera":{"target":[0,0.5,0],"fov":50}}},
            {"id":"target","name":"Target","components":{
                "Transform":{"translation":[0,0.5,0]},
                "Driver":{},
                "Body":{"kind":"kinematic","shape":{"type":"box","halfExtents":[0.25,0.25,0.25]}}
            }}
        ]
    }))
    .unwrap();
    p.scripts.insert(p.game.rules.clone(), script.into());
    let code = crate::cook_rules(script).unwrap();
    let mut run = crate::Run::new(&p, &code, 42, 0).unwrap();

    // Tick 1 moves target from x = 0 -> x = 2 (previous stays x = 0, current becomes x = 2).
    run.advance(1).unwrap();
    // Tick 2 fires with subtick = 0.5; query evaluates between previous (0) and current (2) -> x = 1!
    run.control(json!({"fire": 1.0, "subtick": {"fire": 0.5}})).unwrap();
    run.advance(1).unwrap();
    // Tick 3 clears subtick automatically and observes query hits.
    run.control(json!({})).unwrap();
    run.advance(1).unwrap();

    let state = &run.state.play.as_ref().unwrap().state;
    assert_eq!(state["seenSubtick"], json!(0.5));
    assert_eq!(state["midHits"], json!(["target"]));
    assert_eq!(state["endHits"], json!([]));
    assert!(run.state.play.as_ref().unwrap().subtick.is_empty());

    // Seek/replay determinism: rewinding to tick 0 and replaying yields the exact same digest.
    let digest = run.state.digest();
    let rec = run.recording();
    run.seek(0).unwrap();
    run.advance(3).unwrap();
    assert_eq!(run.state.digest(), digest);
    let mut replay = crate::Run::new(&p, &code, 42, 0).unwrap();
    replay.restore(&rec).unwrap();
    assert_eq!(replay.state.digest(), digest);
}

#[test]
fn subtick_animated_hit_regions_interpolate_between_ticks_and_cache() {
    let script = "return {step(f){return {}}}";
    let p = project_with_enemy(script, vec![sample_hit_region_link("enemy", true)], None, false);
    let code = crate::cook_rules(script).unwrap();
    let mut run = crate::Run::new(&p, &code, 7, 0).unwrap();
    // Advance 15 ticks so head is midway through its ducking animation (x moves smoothly each tick).
    run.advance(15).unwrap();
    let play = run.state.play.as_ref().unwrap();
    let stage = run.nav.stage.as_deref().unwrap();
    let fq = FrameQueries::default();
    let cache = PoseCache::default();

    // Evaluate at subtick = 0.0 (previous tick), 0.5 (midpoint), and 1.0 (current tick).
    let q_at = |st: f32| PhysicsQuery::Ray {
        origin: [0.0, 1.5, 3.0],
        direction: [0.0, 0.0, -1.0],
        distance: 10.0,
        filter: QueryFilter {
            hit_regions: true,
            subtick: Some(st),
            ..Default::default()
        },
    };
    let prev_x = play.previous.get("enemy").unwrap().seconds;
    let cur_x = play.poses.get("enemy").unwrap().seconds;
    assert!(cur_x > prev_x, "animation seconds must advance across ticks");

    // Repeated queries at the same subtick fraction reuse the PoseCache entry.
    let _ = crate::physics::animated::query_physics_at(
        stage, &play.physics, &play.poses, Some(&play.previous), 15, &fq, &cache, &q_at(0.5),
    ).unwrap();
    let _ = crate::physics::animated::query_physics_at(
        stage, &play.physics, &play.poses, Some(&play.previous), 15, &fq, &cache, &q_at(0.5),
    ).unwrap();
    assert_eq!(cache.evaluations(), 1, "same subtick fraction must hit PoseCache");

    let _ = crate::physics::animated::query_physics_at(
        stage, &play.physics, &play.poses, Some(&play.previous), 15, &fq, &cache, &q_at(1.0),
    ).unwrap();
    assert_eq!(cache.evaluations(), 2, "distinct subtick fraction evaluates separately");

    // Out-of-range subtick is rejected cleanly.
    assert!(
        crate::physics::animated::query_physics_at(
            stage, &play.physics, &play.poses, Some(&play.previous), 15, &fq, &cache, &q_at(1.5),
        ).is_err()
    );
}
