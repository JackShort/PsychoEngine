use super::*;
use crate::visual::evaluator::{Local, Node, Playback, Pose, PoseStats, Rig};
use crate::visual::graph::tests as fixtures;
use glam::Mat4;
use std::f32::consts::FRAC_PI_2;

fn send(pose: &mut Presentation, animation: Value) -> Result<()> {
    let change = serde_json::from_value(animation).map_err(|e| e.to_string())?;
    pose.animate(None, None, Some(change))
}
fn ragdoll(pose: &Presentation) -> Option<&Ragdoll> {
    pose.animation.as_ref()?.ragdoll.as_deref()
}
fn bone(node: &str, rotation: Quat, at: Option<[f32; 3]>) -> Bone {
    Bone {
        node: node.into(),
        rotation: rotation.to_array(),
        translation: at,
    }
}
/// Lying on the back turns the chest axis (+Z) to the sky.
fn face_up() -> Quat {
    Quat::from_rotation_x(-FRAC_PI_2)
}
fn face_down() -> Quat {
    Quat::from_rotation_x(FRAC_PI_2)
}

#[test]
fn a_request_starts_eases_and_releases_a_ragdoll_on_exact_ticks() {
    let mut pose = Presentation::default();
    // Bones need a ragdoll to belong to, and a failed request changes nothing.
    assert!(send(&mut pose, json!({"ragdoll":{"bones":[]}})).unwrap_err().contains("active:true"));
    send(&mut pose, json!({"ragdoll":{"active":false,"blendOut":0.2}})).unwrap();
    assert!(ragdoll(&pose).is_none());

    let hips = bone("hips", face_up(), Some([3., 0.2, -1.]));
    send(&mut pose, json!({"graph":{"id":"hero"},"ragdoll":{"active":true,"blendIn":0.1,"bones":[hips]}})).unwrap();
    let live = ragdoll(&pose).unwrap();
    assert_eq!((live.phase, live.weight, live.bones.len()), (Phase::Simulated, 0., 1));
    for bad in [
        json!({"bones":[{"node":"hips","rotation":[0,0,0,0]}]}),
        json!({"bones":[{"node":"hips","rotation":[0,0,0,2]}]}),
        json!({"bones":[{"node":"","rotation":[0,0,0,1]}]}),
        json!({"bones":[{"node":"hips","rotation":[0,0,0,1],"translation":[1e9,0,0]}]}),
        json!({"bones":[{"node":"a","rotation":[0,0,0,1]},{"node":"a","rotation":[0,0,0,1]}]}),
        json!({"bones":(0..=MAX_BONES).map(|i|json!({"node":format!("b{i}"),"rotation":[0,0,0,1]})).collect::<Vec<_>>()}),
        json!({"blendIn":11}),
        json!({"blendOut":-1}),
        json!({"weight":1}),
        json!({"active":false,"getUp":{"node":"head"}}),
        json!({"active":false,"getUp":{"node":"hips","axis":[0,0,0]}}),
        json!({"active":false,"getUp":{"node":"hips","up":"bad id"}}),
    ] {
        let before = pose.clone();
        assert!(send(&mut pose, json!({"ragdoll":bad.clone()})).is_err(), "{bad}");
        assert_eq!(pose, before);
    }
    // A slightly denormalized rotation is accepted and stored as a unit.
    send(&mut pose, json!({"ragdoll":{"bones":[{"node":"hips","rotation":[0,0,0,1.005]}]}})).unwrap();
    assert_eq!(ragdoll(&pose).unwrap().bones[0].rotation, [0., 0., 0., 1.]);
    send(&mut pose, json!({"ragdoll":{"active":true,"bones":[hips]}})).unwrap();

    // Six ticks of blend in: half way after three, whole after six.
    let mut weights = vec![];
    for _ in 0..7 {
        pose.advance_animation();
        weights.push(ragdoll(&pose).unwrap().weight);
    }
    assert_eq!((weights[2], weights[5], weights[6]), (0.5, 1., 1.));
    assert!(weights.windows(2).all(|w| w[0] <= w[1]));

    // Releasing reads how the body lies, enters the get-up state on the
    // graph and freezes the pose. Later bones are ignored.
    let plan = json!({"node":"hips","up":"rise","down":"roll"});
    send(&mut pose, json!({"ragdoll":{"active":false,"blendOut":0.2,"getUp":plan}})).unwrap();
    let animation = pose.animation.as_ref().unwrap();
    let held = animation.ragdoll.as_deref().unwrap();
    assert_eq!((held.phase, held.weight, held.elapsed), (Phase::Recovering, 1., 0.));
    let recovery = held.recovery.as_ref().unwrap();
    assert!(recovery.face_up);
    assert_eq!(recovery.state.as_deref(), Some("rise"));
    assert_eq!(recovery.position, Some([3., 0.2, -1.]));
    assert!((recovery.heading[0]).abs() < 1e-6 && (recovery.heading[1] + 1.).abs() < 1e-6);
    assert_eq!(
        animation.graph.as_ref().unwrap().enter,
        Some(graph::Enter { state: "rise".into(), blend: 0., offset: 0., ..Default::default() })
    );
    let moved = bone("hips", face_down(), Some([9., 9., 9.]));
    send(&mut pose, json!({"ragdoll":{"active":false,"bones":[moved]}})).unwrap();
    assert_eq!(ragdoll(&pose).unwrap().bones[0], hips);

    // Twelve ticks of blend out. The ragdoll leaves on the tick after zero.
    let mut weights = vec![];
    for _ in 0..12 {
        pose.advance_animation();
        weights.push(ragdoll(&pose).unwrap().weight);
    }
    assert_eq!((weights[5], weights[11]), (0.5, 0.));
    assert!(weights.windows(2).all(|w| w[0] >= w[1]));
    pose.advance_animation();
    assert!(ragdoll(&pose).is_none());

    // Face down picks the other state. No graph is needed to recover.
    let mut prone = Presentation::default();
    send(&mut prone, json!({"ragdoll":{"active":true,"bones":[bone("hips", face_down(), None)]}})).unwrap();
    assert_eq!(ragdoll(&prone).unwrap().weight, 1.);
    send(&mut prone, json!({"ragdoll":{"active":false,"blendOut":0,"getUp":plan}})).unwrap();
    let held = ragdoll(&prone).unwrap();
    let recovery = held.recovery.as_ref().unwrap();
    assert_eq!((held.weight, recovery.face_up, recovery.state.as_deref()), (0., false, Some("roll")));
    assert_eq!((recovery.position, recovery.heading), (None, [0., 1.]));
    // A hit during the get-up starts again from the frozen pose.
    send(&mut prone, json!({"ragdoll":{"active":true}})).unwrap();
    let again = ragdoll(&prone).unwrap();
    assert_eq!((again.phase, again.weight, again.bones.len()), (Phase::Simulated, 1., 1));
    assert!(again.recovery.is_none());
    send(&mut prone, json!({"ragdoll":{"enabled":false}})).unwrap();
    assert!(ragdoll(&prone).is_none());

    // Saved state round trips, bones included.
    let text = serde_json::to_string(&pose_with(vec![hips.clone()], 0.25)).unwrap();
    let back: Animation = serde_json::from_str(&text).unwrap();
    assert_eq!(back.ragdoll.unwrap().bones, vec![hips]);
}

/// hips → spine → head, with an arm on the spine that is never supplied.
fn rig() -> Rig {
    let node = |name: &str, parent, at: [f32; 3]| Node {
        name: name.into(),
        parent,
        rest: Local {
            translation: at,
            ..Default::default()
        },
        matrix: None,
    };
    Rig {
        nodes: vec![
            node("hips", None, [0., 1., 0.]),
            node("spine", Some(0), [0., 0.5, 0.]),
            node("head", Some(1), [0., 0.4, 0.]),
            node("arm", Some(1), [0.3, 0., 0.]),
        ],
        ..Default::default()
    }
}
fn pose_with(bones: Vec<Bone>, weight: f32) -> Animation {
    Animation {
        ragdoll: Some(Box::new(Ragdoll {
            weight,
            bones,
            ..Default::default()
        })),
        ..Default::default()
    }
}
fn evaluate(rig: &Rig, animation: &Animation, model: Mat4) -> (Pose, PoseStats) {
    let mut pose = Pose::default();
    let stats = rig.controlled(
        &[],
        Playback {
            clip: None,
            seconds: 0.,
            speed: 1.,
            looping: true,
            animation: Some(animation),
            model,
        },
        &mut pose,
    );
    (pose, stats)
}
/// World rotation and position of a node, as physics would see it.
fn world(pose: &Pose, model: Mat4, node: usize) -> (Quat, Vec3) {
    let (_, q, p) = (model * pose.world[node]).to_scale_rotation_translation();
    (q, p)
}
fn close(a: Vec3, b: [f32; 3]) {
    assert!((a - Vec3::from_array(b)).length() < 1e-4, "{a} is not {b:?}");
}
fn same(a: Quat, b: Quat) {
    assert!(a.dot(b).abs() > 1. - 1e-5, "{a} is not {b}");
}

#[test]
fn the_evaluator_blends_world_bones_over_the_animated_pose() {
    let rig = rig();
    // An actor standing away from the origin and turned a quarter.
    let model = Mat4::from_rotation_translation(Quat::from_rotation_y(FRAC_PI_2), Vec3::new(10., 0., 5.));
    let (standing, _) = evaluate(&rig, &Animation::default(), model);
    close(world(&standing, model, 0).1, [10., 1., 5.]);
    close(world(&standing, model, 3).1, [10., 1.5, 4.7]);

    // Hips lie on their side at a world position. The spine brings only a
    // rotation, so it keeps its distance from the hips.
    let side = Quat::from_rotation_z(FRAC_PI_2);
    let fallen = vec![
        bone("spine", side, None),
        bone("hips", side, Some([12., 0.2, 5.])),
        bone("tail", side, None),
    ];
    let (pose, stats) = evaluate(&rig, &pose_with(fallen.clone(), 1.), model);
    assert_eq!((stats.ragdoll, stats.unresolved), (2, 1));
    let (q, p) = world(&pose, model, 0);
    same(q, side);
    close(p, [12., 0.2, 5.]);
    let (q, p) = world(&pose, model, 1);
    same(q, side);
    close(p, [11.5, 0.2, 5.]);
    // Bones nobody supplied ride along on their animated local pose.
    let (q, p) = world(&pose, model, 2);
    same(q, side);
    close(p, [11.1, 0.2, 5.]);
    close(world(&pose, model, 3).1, [11.5, 0.5, 5.]);
    assert_eq!(pose.world.len(), rig.nodes.len());

    // Half weight sits half way in position and in angle.
    let (half, _) = evaluate(&rig, &pose_with(fallen.clone(), 0.5), model);
    let (q, p) = world(&half, model, 0);
    close(p, [11., 0.6, 5.]);
    let upright = world(&standing, model, 0).0;
    let whole = upright.angle_between(side);
    assert!((q.angle_between(upright) - whole / 2.).abs() < 1e-4);
    assert!((q.angle_between(side) - whole / 2.).abs() < 1e-4);
    // No weight and no bones leave the animated pose untouched.
    for idle in [pose_with(fallen.clone(), 0.), pose_with(vec![], 1.)] {
        let (pose, stats) = evaluate(&rig, &idle, model);
        assert_eq!(stats.ragdoll, 0);
        assert_eq!(pose.world, standing.world);
    }

    // Actors that share a clip time share one cached pose. A ragdolled
    // actor never takes part, in either direction.
    let mut budget = 1 << 16;
    let mut cache = crate::visual::evaluator::ClipSamples::for_model(&rig, 4, &mut budget);
    let plain = Animation::default();
    let down = pose_with(fallen.clone(), 1.);
    let mut reuse = vec![];
    for animation in [&plain, &down, &plain, &down] {
        let playback = Playback {
            clip: None,
            seconds: 0.,
            speed: 1.,
            looping: true,
            animation: Some(animation),
            model,
        };
        let mut out = Pose::default();
        let (_, _, reused) = cache.sample(&rig, &[], playback, &mut out, Default::default());
        let expect = if animation.ragdoll.is_some() { &pose } else { &standing };
        assert_eq!(out.world, expect.world);
        reuse.push(reused);
    }
    assert_eq!(reuse, [false, false, true, false]);

    // Capturing a pose and supplying it back changes nothing. This is how
    // physics seeds its bodies from the animated pose.
    let mut seed = vec![];
    let names = ["hips", "spine", "head", "arm", "tail"];
    assert_eq!(capture(&rig, &pose, model, names, &mut seed), 1);
    assert_eq!(seed.len(), 4);
    check(&mut seed).unwrap();
    let (again, stats) = evaluate(&rig, &pose_with(seed, 1.), model);
    assert_eq!(stats.ragdoll, 4);
    for i in 0..rig.nodes.len() {
        let ((q, p), (r, o)) = (world(&again, model, i), world(&pose, model, i));
        same(q, r);
        close(p, o.to_array());
    }

    // Between ticks the weight and the bones are half way from the last.
    let last = Presentation {
        animation: Some(pose_with(vec![bone("hips", Quat::IDENTITY, Some([0., 1., 0.]))], 0.2)),
        ..Default::default()
    };
    let now = Presentation {
        animation: Some(pose_with(vec![bone("hips", side, Some([2., 0., 0.]))], 0.4)),
        ..Default::default()
    };
    let mixed = interpolate(&now, &last, 0.5).unwrap().ragdoll.unwrap();
    assert!((mixed.weight - 0.3).abs() < 1e-6);
    assert_eq!(mixed.bones[0].translation, Some([1., 0.5, 0.]));
    same(Quat::from_array(mixed.bones[0].rotation), Quat::from_rotation_z(FRAC_PI_2 / 2.));
    assert_eq!(interpolate(&now, &last, 1.).unwrap().ragdoll, now.animation.as_ref().unwrap().ragdoll);
    // A ragdoll that started this tick grows from nothing.
    let fresh = interpolate(&now, &Presentation::default(), 0.5).unwrap().ragdoll.unwrap();
    assert!((fresh.weight - 0.2).abs() < 1e-6);
}

/// Stands in for a physics world: fixed bones per actor.
struct Synthetic(BTreeMap<String, Vec<Bone>>);
impl PoseSource for Synthetic {
    fn bones(&self, actor: &str, out: &mut Vec<Bone>) -> bool {
        let Some(list) = self.0.get(actor) else {
            return false;
        };
        out.extend(list.iter().cloned());
        true
    }
}

#[test]
fn a_pose_source_feeds_live_ragdolls_only() {
    let start = json!({"ragdoll":{"active":true,"bones":[bone("hips", Quat::IDENTITY, None)]}});
    let mut poses = BTreeMap::new();
    for id in ["falling", "rising", "standing", "unknown", "frozen"] {
        let mut pose = Presentation::default();
        if id != "standing" {
            send(&mut pose, start.clone()).unwrap();
        }
        if id == "rising" {
            send(&mut pose, json!({"ragdoll":{"active":false}})).unwrap();
        }
        poses.insert(id.to_string(), pose);
    }
    let fresh = vec![bone("hips", face_up(), Some([1., 2., 3.])), bone("spine", face_up(), None)];
    let source = Synthetic(
        ["falling", "rising", "standing", "frozen"]
            .into_iter()
            .map(|id| (id.to_string(), fresh.clone()))
            .collect(),
    );
    let mut locks = crate::Locks::default();
    locks.actors.insert("frozen".into());
    assert_eq!(supply(&mut poses, &source, &locks).unwrap(), 1);
    assert_eq!(ragdoll(&poses["falling"]).unwrap().bones, fresh);
    for id in ["rising", "unknown", "frozen"] {
        assert_eq!(ragdoll(&poses[id]).unwrap().bones.len(), 1, "{id}");
    }
    assert!(ragdoll(&poses["standing"]).is_none());
    // Freezing animation holds every pose.
    locks.actors.clear();
    locks.systems.insert("animation".into());
    assert_eq!(supply(&mut poses, &source, &locks).unwrap(), 0);
    assert_eq!(supply(&mut poses, &source, &crate::Locks::default()).unwrap(), 2);
    // A broken simulation is named, and the stored pose is kept.
    let broken = Synthetic([("falling".to_string(), vec![bone("hips", Quat::from_xyzw(0., 0., 0., 0.), None)])].into());
    let error = supply(&mut poses, &broken, &crate::Locks::default()).unwrap_err();
    assert!(error.starts_with("actors.falling:"), "{error}");
    assert_eq!(ragdoll(&poses["falling"]).unwrap().bones, fresh);
}

fn project() -> crate::Project {
    let mut p = fixtures::scripted();
    let mut hero = fixtures::hero();
    hero["states"]["rise"] = json!({"clip":"jump","looping":false});
    hero["states"]["roll"] = json!({"clip":"walk","looping":false});
    for from in ["rise", "roll"] {
        hero["transitions"]
            .as_array_mut()
            .unwrap()
            .push(json!({"from":from,"to":"idle","exit":1,"blend":0.2}));
    }
    p.game.play = Some(serde_json::from_value(json!({"animation":{"graphs":{"hero":hero}}})).unwrap());
    p
}
/// Falls on tick 20 with bones the script makes up, lets go on tick 50 and
/// moves the actor to where the body came to rest.
const FALL: &str = r#"function step(f){
    const a=f.actors.actor
    const r=a.animation?a.animation.ragdoll:null
    const t=f.tick
    const animation={graph:{id:"hero"}}
    if(t>=20&&t<50) animation.ragdoll={active:true,blendIn:0.1,bones:[
        {node:"hips",rotation:[-0.70710677,0,0,0.70710677],translation:[0.05*(t-20),0.2,1]},
        {node:"spine",rotation:[-0.70710677,0,0,0.70710677]}]}
    if(t>=50) animation.ragdoll={active:false,blendOut:0.2,getUp:{node:"hips",up:"rise",down:"roll"}}
    const rest=r&&r.recovery?r.recovery.position:null
    const at=rest?[rest[0],0,rest[2]]:a.translation
    const seen=(f.state.seen||0)+(r?1:0)
    const leaked=(f.state.leaked||0)+(r&&r.bones?1:0)
    return {state:{seen,leaked,weight:r?r.weight:-1,phase:r?r.phase:"",state:a.animation&&a.animation.graph?a.animation.graph.state:"",
        events:(f.state.events||0)+a.markers.length},
        actors:{actor:{translation:at,animation}}}
} return {step}"#;

#[test]
fn a_scripted_fall_blends_into_a_get_up_state_and_replays() {
    let mut p = project();
    let mut run = fixtures::start(&mut p, FALL, 300);
    let actor = |run: &crate::Run| run.state.play.as_ref().unwrap().poses["actor"].clone();
    let state = |run: &crate::Run| {
        let a = actor(run).animation.unwrap();
        a.graph.unwrap().state
    };
    run.advance(19).unwrap();
    assert!(ragdoll(&actor(&run)).is_none());
    run.advance(4).unwrap();
    // Started on tick 20 with weight 0, three ticks into a six tick blend.
    let live = actor(&run);
    let live = ragdoll(&live).unwrap();
    assert_eq!((live.phase, live.weight, live.bones.len()), (Phase::Simulated, 0.5, 2));
    assert_eq!(live.bones[0].translation, Some([0.05 * 3., 0.2, 1.]));
    run.advance(26).unwrap();
    let fallen = run.recording();
    let live = actor(&run);
    assert_eq!(ragdoll(&live).unwrap().weight, 1.);
    assert_eq!(state(&run), "idle");

    // Tick 50 releases: the frozen pose is the last one physics supplied,
    // the graph is in the get-up state and the blend back has begun.
    run.advance(1).unwrap();
    let released = actor(&run);
    let held = ragdoll(&released).unwrap();
    assert_eq!((held.phase, held.weight), (Phase::Recovering, 1.));
    assert_eq!(held.bones[0].translation, Some([0.05 * 29., 0.2, 1.]));
    let recovery = held.recovery.clone().unwrap();
    assert_eq!((recovery.face_up, recovery.state.as_deref()), (true, Some("rise")));
    assert_eq!(state(&run), "rise");
    let machine = released.animation.as_ref().unwrap().graph.as_ref().unwrap();
    assert_eq!((machine.since, machine.samples.len(), machine.samples[0].clip.as_str()), (50, 1, "jump"));
    // Gameplay saw the recovery on the next tick and moved the actor there.
    run.advance(1).unwrap();
    assert_eq!(actor(&run).translation, [0.05 * 29., 0., 1.]);
    run.advance(5).unwrap();
    assert_eq!(ragdoll(&actor(&run)).unwrap().weight, 0.5);
    run.advance(6).unwrap();
    assert_eq!(ragdoll(&actor(&run)).unwrap().weight, 0.);
    run.advance(1).unwrap();
    assert!(ragdoll(&actor(&run)).is_none());
    // The get-up clip lasts 30 ticks, then the machine carries on by itself.
    assert_eq!(state(&run), "rise");
    run.advance(40).unwrap();
    assert_eq!(state(&run), "idle");
    let frame = run.state.play.as_ref().unwrap();
    // Present from tick 20 to tick 62, seen by gameplay one tick later.
    assert_eq!(frame.state["seen"], 43);
    assert_eq!(frame.state["leaked"], 0);
    assert_eq!(frame.state["weight"], -1);
    // The get-up clip's markers fired as for any other state.
    assert_eq!(frame.state["events"], 2);

    let digest = run.state.digest();
    let tick = run.state.tick;
    run.seek(35).unwrap();
    run.advance(tick - 35).unwrap();
    assert_eq!(run.state.digest(), digest);
    run.restore(&fallen).unwrap();
    run.advance(tick - 49).unwrap();
    assert_eq!(run.state.digest(), digest);

    // Freezing animation holds the blend where it is.
    let mut p = project();
    let mut run = fixtures::start(&mut p, FALL, 300);
    run.advance(22).unwrap();
    let before = actor(&run);
    run.intervene(json!({"freeze":{"systems":["animation"]}})).unwrap();
    run.advance(10).unwrap();
    assert_eq!(actor(&run).animation, before.animation);

    // A get-up state the graph lacks stops the run with the actor named.
    let mut p = project();
    let src = FALL.replace(r#"up:"rise""#, r#"up:"stand""#);
    let mut run = fixtures::start(&mut p, &src, 300);
    run.advance(49).unwrap();
    let error = run.advance(1).unwrap_err();
    assert!(error.contains("actors.actor") && error.contains("stand"), "{error}");
}

#[test]
fn per_bone_and_per_region_weights_drive_partial_body_ragdoll() {
    let rig = rig();
    let model = Mat4::IDENTITY;
    let (standing, _) = evaluate(&rig, &Animation::default(), model);
    let side = Quat::from_rotation_z(FRAC_PI_2);
    let bones = vec![
        bone("hips", side, Some([2., 0.2, 0.])),
        bone("spine", side, None),
        bone("arm", side, None),
    ];

    // Partial-body ragdoll: hips & spine stay fully animated (default: 0),
    // while the upperArm region is 100% physics-driven.
    let mut weights = BlendWeights {
        default: 0.,
        ..Default::default()
    };
    weights.regions.insert("upperArm".into(), 1.);
    let anim = Animation {
        ragdoll: Some(Box::new(Ragdoll {
            weight: 1.,
            bones: bones.clone(),
            weights: weights.clone(),
            ..Default::default()
        })),
        ..Default::default()
    };
    let (pose, stats) = evaluate(&rig, &anim, model);
    assert_eq!(stats.ragdoll, 1);
    // Hips and spine remain untouched at their standing pose.
    assert_eq!(pose.world[0], standing.world[0]);
    assert_eq!(pose.world[1], standing.world[1]);
    // Arm is rotated to physics `side` while staying attached to standing spine.
    let (arm_q, arm_p) = world(&pose, model, 3);
    same(arm_q, side);
    close(arm_p, world(&standing, model, 3).1.to_array());

    // Per-bone override takes precedence over per-region and default weights.
    let mut override_weights = weights.clone();
    override_weights.bones.insert("arm".into(), 0.5);
    let anim_half = Animation {
        ragdoll: Some(Box::new(Ragdoll {
            weight: 1.,
            bones: bones.clone(),
            weights: override_weights,
            ..Default::default()
        })),
        ..Default::default()
    };
    let (half, _) = evaluate(&rig, &anim_half, model);
    let (arm_half_q, _) = world(&half, model, 3);
    let full_angle = world(&standing, model, 3).0.angle_between(side);
    assert!((arm_half_q.angle_between(world(&standing, model, 3).0) - full_angle * 0.5).abs() < 1e-4);

    // Subframe interpolation eases per-region/per-bone weights smoothly.
    let old = Presentation {
        animation: Some(anim_half.clone()),
        ..Default::default()
    };
    let now = Presentation {
        animation: Some(anim.clone()),
        ..Default::default()
    };
    let mid = interpolate(&now, &old, 0.5).unwrap().ragdoll.unwrap();
    assert!((mid.bone_weight("arm") - 0.75).abs() < 1e-5);
}

#[test]
fn drive_profiles_weights_and_impact_triggers_validate_and_round_trip() {
    let mut pose = Presentation::default();
    // Arm an impact trigger without entering Simulated yet.
    send(
        &mut pose,
        json!({"ragdoll":{"impactTrigger":{"impulse":25.0,"regions":["chest","head"],"blendIn":0.05,"drive":{"frequency":4.0,"dampingRatio":0.8,"regions":{"upperArm":{"frequency":0.0,"dampingRatio":0.0}}}}}}),
    )
    .unwrap();
    let armed = ragdoll(&pose).unwrap();
    assert_eq!((armed.phase, armed.weight), (Phase::Armed, 0.));
    assert!(armed.impact_trigger.is_some());
    // Stepping an armed ragdoll keeps it armed at weight 0.
    pose.advance_animation();
    assert_eq!(ragdoll(&pose).unwrap().phase, Phase::Armed);

    // Validate drive/weights/impactTrigger precedence & bounds.
    send(
        &mut pose,
        json!({"ragdoll":{"active":true,"drive":{"frequency":6.0,"dampingRatio":1.0,"maxAcceleration":500.0,"regions":{"forearm":{"frequency":2.0,"dampingRatio":0.7}},"bones":{"mixamorig:LeftForeArm":{"frequency":0.0,"dampingRatio":0.0}}},"weights":{"default":0.2,"regions":{"upperArm":0.8},"bones":{"arm":1.0}},"bones":[{"node":"hips","rotation":[0,0,0,1]}]}}),
    )
    .unwrap();
    let live = ragdoll(&pose).unwrap();
    let drive = live.drive.as_ref().unwrap();
    assert_eq!(drive.resolve("mixamorig:LeftForeArm", Some("forearm")).frequency, 0.);
    assert_eq!(drive.resolve("mixamorig:RightForeArm", Some("forearm")).frequency, 2.);
    assert_eq!(drive.resolve("mixamorig:Spine", Some("spine")).frequency, 6.);
    assert!((live.bone_weight("arm") - 1.).abs() < 1e-6);
    assert!((live.bone_weight("leftArm") - 0.8).abs() < 1e-6);
    assert!((live.bone_weight("hips") - 0.2).abs() < 1e-6);

    // Serialization round-trip preserves drive, weights, and impactTrigger identically.
    let saved = serde_json::to_string(&pose).unwrap();
    let back: Presentation = serde_json::from_str(&saved).unwrap();
    assert_eq!(back, pose);

    // Clearing drive with null goes limp; clearing impactTrigger disarms.
    send(&mut pose, json!({"ragdoll":{"drive":null}})).unwrap();
    assert!(ragdoll(&pose).unwrap().drive.is_none());

    // After recovery with an impactTrigger still armed, ragdoll returns to Armed.
    send(&mut pose, json!({"ragdoll":{"active":false,"blendOut":0.0}})).unwrap();
    pose.advance_animation();
    assert_eq!(ragdoll(&pose).unwrap().phase, Phase::Armed);
    send(&mut pose, json!({"ragdoll":{"impactTrigger":null}})).unwrap();
    assert!(ragdoll(&pose).unwrap().impact_trigger.is_none());
    send(&mut pose, json!({"ragdoll":{"enabled":false}})).unwrap();
    assert!(ragdoll(&pose).is_none());

    // Invalid inputs fail atomically.
    let before = pose.clone();
    for bad in [
        json!({"active":true,"drive":{"frequency":31.0,"dampingRatio":1.0}}),
        json!({"active":true,"drive":{"frequency":3.0,"dampingRatio":1.0,"regions":{"wing":{"frequency":2.0,"dampingRatio":1.0}}}}),
        json!({"active":true,"weights":{"default":1.5}}),
        json!({"active":true,"weights":{"regions":{"wing":0.5}}}),
        json!({"impactTrigger":{"impulse":0.0}}),
        json!({"impactTrigger":{"impulse":10.0,"regions":["tail"]}}),
        json!({"impactTrigger":{"impulse":10.0,"impulseScale":3.0}}),
    ] {
        assert!(send(&mut pose, json!({"ragdoll":bad.clone()})).is_err(), "{bad}");
        assert_eq!(pose, before);
    }
}
