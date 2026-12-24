use super::*;

#[test]
fn toe_plant_is_optional_bounded_and_keeps_legacy_requests_stable() {
    let mut q:LocomotionRequest=serde_json::from_str("{}").unwrap();
    assert_eq!(q.toe_plant,1.);
    let written = serde_json::to_value(&q).unwrap();
    assert!(written.get("toePlant").is_none() && written.get("maxSlide").is_none());
    for value in [-0.1,1.01,f32::NAN] {
        q.toe_plant=value;
        assert!(q.validate().is_err());
    }
    q.toe_plant=0.;
    q.validate().unwrap();
    assert_eq!(serde_json::to_value(&q).unwrap()["toePlant"],0.);
}

fn clip(kind: Gait, phase: f32, path: [f32; 2]) -> MotionClip {
    let rig = GaitRig {
        pelvis: "hips".into(),
        features: vec![],
        feet: ["left", "right"]
            .into_iter()
            .map(|s| Foot {
                root: format!("hip_{s}"),
                joint: format!("knee_{s}"),
                node: s.into(),
                toe: None,
                sole: [0., -0.08, 0.],
                up: Vec3::Y.to_array(),
                forward: Vec3::Z.to_array(),
                height: 0.08,
            })
            .collect(),
    };
    let samples = (0..=20)
        .map(|i| {
            let t = i as f32 / 20.;
            let gait = (t * TAU + phase).sin();
            let foot = (gait * 300.).round() as i16;
            GaitSample {
                path: [
                    (path[0] * t * 1000.).round() as i32,
                    (path[1] * t * 1000.).round() as i32,
                    0,
                ],
                pose: vec![[0, 990, 0], [100, 0, foot], [-100, 0, -foot]],
                contacts: if gait > 0. { 1 } else { 2 },
            }
        })
        .collect();
    MotionClip {
        seconds: 1.,
        locomotion: Some(GaitTrack {
            kind,
            looping: kind.loops(),
            rig,
            follow_joint: vec![],
            samples,
        }),
        ..Default::default()
    }
}
fn locomotion() -> Animation {
    Animation {
        locomotion: Some(Box::default()),
        ..Default::default()
    }
}
#[test]
fn match_selects_pose_phase_and_graph_restarts_the_clip() {
    let db = MotionIndex::new(&Motion::from([
        ("walk".into(), clip(Gait::Cycle, 0., [0., 1.])),
        ("run".into(), clip(Gait::Cycle, PI, [0., 3.])),
    ]))
    .unwrap();
    let mut q = LocomotionRequest {
        velocity: Some([0., 0., 3.]),
        ..Default::default()
    };
    let chosen = db.select(&q, Some("walk"), 0.25, 1.).unwrap();
    q.mode = SearchMode::Graph;
    let graph = db.select(&q, Some("walk"), 0.25, 1.).unwrap();
    assert_eq!(chosen.clip, "run");
    assert_eq!(graph.clip, "run");
    assert_eq!(graph.frame, 0);
    assert_eq!(chosen.frame, 15);
    assert!(chosen.position_rms < 0.001 && chosen.velocity_rms < 0.001);
    assert!(chosen.cost.total < graph.cost.total);
    assert_eq!(chosen.changed_contacts, 0);
    assert_eq!(chosen.candidates, 40);
    q.mode = SearchMode::Match;
    q.velocity = Some([0., 0., 5.]);
    let subsequent = db.select(&q, Some("run"), 0.766, 1.).unwrap();
    assert!(!subsequent.jump);
    assert_eq!(subsequent.seconds, 0.766);
    assert_eq!(subsequent.rate, q.max_rate);
    assert_eq!(subsequent.reason, "continue");
}

#[test]
fn future_path_breaks_an_identical_pose_and_stride_tie() {
    let straight = clip(Gait::Cycle, 0., [0., 1.]);
    let mut bend = straight.clone();
    let samples = &mut bend.locomotion.as_mut().unwrap().samples;
    for (i, s) in samples.iter_mut().enumerate() {
        s.path[0] = (i.min(20 - i) * 80) as i32;
    }
    let db = MotionIndex::new(&Motion::from([("a".into(), straight), ("b".into(), bend)])).unwrap();
    let mut q = LocomotionRequest {
        velocity: Some([0., 0., 1.]),
        path: Some([[0.32, 0.2], [0.64, 0.4], [0.48, 0.7]]),
        ..Default::default()
    };
    let chosen = db.select(&q, Some("a"), 0., 1.).unwrap();
    assert_eq!(chosen.clip, "b");
    assert!(chosen.cost.trajectory < 0.001);
    q.mode = SearchMode::Graph;
    assert_eq!(db.select(&q, Some("a"), 0., 1.).unwrap().clip, "a");
    q.mode = SearchMode::Match;
    // At 1.25× the look-ahead crosses the bend, then returns to centre.
    // Scaling the displacement would overshoot by 40 cm on the last ray.
    q.velocity = Some([0., 0., 1.25]);
    q.path = Some([[0.4, 0.25], [0.8, 0.50], [0.2, 0.875]]);
    let warped = db.select(&q, Some("a"), 0., 1.).unwrap();
    assert_eq!(warped.clip, "b");
    assert!((warped.cost.trajectory - 0.13 * 0.25 * 0.25).abs() < 1e-5);
    q.velocity = Some([0., 0., 1.]);
    q.path = None;
    q.normal = Some([0., 1., 1.]);
    let incline = db.select(&q, None, 0., 1.).unwrap();
    assert!((incline.rate - 2f32.sqrt()).abs() < 1e-5);
}

#[test]
fn phase_jumps_skip_past_markers_and_root_teleports() {
    let mut c = clip(Gait::Cycle, 0., [0., 1.]);
    c.markers = vec![
        Marker {
            name: "early".into(),
            time: 0.1,
        },
        Marker {
            name: "step".into(),
            time: 0.8,
        },
    ];
    c.root = vec![[0.; 3], [0., 0., 1.]];
    let mut timelines = Timelines::default();
    timelines.actors.insert(
        "a".into(),
        Binding {
            asset: "hero".into(),
            scale: Vec3::ONE,
            rotation: Quat::IDENTITY,
            offset: Vec3::ZERO,
            speed: 1.,
            looping: true,
        },
    );
    timelines
        .clips
        .insert("hero".into(), Motion::from([("run".into(), c)]));
    let mut actor = json!({});
    let old = Presentation {
        clip: Some("walk".into()),
        seconds: 0.17,
        ..Default::default()
    };
    let mut pose = Presentation {
        animation: Some(locomotion()),
        clip: Some("run".into()),
        seconds: 0.75,
        ..Default::default()
    };
    let control = pose
        .animation
        .as_mut()
        .unwrap()
        .locomotion
        .as_mut()
        .unwrap();
    control.jumped = true;
    control.looping = true;
    timelines
        .decorate("a", &mut actor, Some(&old), &pose)
        .unwrap();
    assert_eq!(actor["markers"], json!([]));
    assert_eq!(actor["rootDelta"], json!([0., 0., 0.]));
    let mut next = pose.clone();
    next.animation
        .as_mut()
        .unwrap()
        .locomotion
        .as_mut()
        .unwrap()
        .jumped = false;
    next.seconds = 0.85;
    timelines
        .decorate("a", &mut actor, Some(&pose), &next)
        .unwrap();
    assert_eq!(actor["markers"], json!(["step"]));
    assert!((actor["rootDelta"][2].as_f64().unwrap() - 0.1).abs() < 1e-5);
    let mut restart = next.clone();
    restart.animate(None, Some(0.), None).unwrap();
    timelines
        .decorate("a", &mut actor, Some(&next), &restart)
        .unwrap();
    assert_eq!(actor["rootDelta"], json!([0., 0., 0.]));
    assert_eq!(actor["markers"], json!([]));
    let mut moving = restart.clone();
    moving.advance_animation();
    timelines
        .decorate("a", &mut actor, Some(&restart), &moving)
        .unwrap();
    assert!((actor["rootDelta"][2].as_f64().unwrap() - 1. / 60.).abs() < 1e-5);
}

#[test]
fn strict_track_validation_and_opt_out() {
    let sample = clip(Gait::Cycle, 0., [0., 1.]);
    let mut db = Motion::from([("a".into(), sample.clone()), ("b".into(), sample)]);
    assert!(validate_motion(&db).is_ok());
    db.get_mut("a")
        .unwrap()
        .locomotion
        .as_mut()
        .unwrap()
        .samples[3]
        .contacts = 4;
    assert!(validate_motion(&db).is_err());
    let a = db.get_mut("a").unwrap().locomotion.as_mut().unwrap();
    a.samples[3].contacts = 3;
    assert!(serde_json::to_value(&*a).unwrap().get("followJoint").is_none());
    for (shares, fine) in [(vec![1., 0.], true), (vec![1.], false), (vec![1., 1.1], false), (vec![], true)] {
        db.get_mut("a").unwrap().locomotion.as_mut().unwrap().follow_joint = shares;
        assert_eq!(validate_motion(&db).is_ok(), fine);
    }
    let a = db.get_mut("a").unwrap().locomotion.as_mut().unwrap();
    a.rig.feet.reverse();
    assert!(validate_motion(&db).is_err());
    for req in [
        json!({"interval":0}),
        json!({"plant":1.5}),
        json!({"maxPin":0}),
        json!({"maxSlide":0}),
        json!({"minRate":2.0,"maxRate":0.2}),
        json!({"facing":[0,0]}),
        json!({"normal":[1,-1,0]}),
        json!({"action":""}),
    ] {
        assert!(
            serde_json::from_value::<LocomotionRequest>(req)
                .unwrap()
                .validate()
                .is_err()
        )
    }
    let mut pose = Presentation {
        animation: Some(locomotion()),
        ..Default::default()
    };
    let changes = serde_json::from_value(json!({"locomotion":{"enabled":false}})).unwrap();
    pose.animate(None, None, Some(changes)).unwrap();
    assert!(pose.animation.unwrap().locomotion.is_none());
}

#[test]
fn preview_preserves_actor_transform_and_manual_clock() {
    let db = MotionIndex::new(&Motion::from([(
        "cycle".into(),
        clip(Gait::Cycle, 0., [0., 1.]),
    )]))
    .unwrap();
    let mut pose = Presentation {
        translation: [3., 0., 2.],
        seconds: 0.4,
        clip: Some("cycle".into()),
        animation: Some(locomotion()),
        ..Default::default()
    };
    pose.animation
        .as_mut()
        .unwrap()
        .locomotion
        .as_mut()
        .unwrap()
        .request
        .mode = SearchMode::Manual;
    db.preview(
        &mut pose,
        Mat4::from_translation(Vec3::new(3., 0., 2.)),
        1.,
        0.14,
    )
    .unwrap();
    assert_eq!(pose.seconds, 0.4);
    assert_eq!(pose.translation, [3., 0., 2.]);
    let gait = pose.animation.unwrap().locomotion.unwrap();
    assert!(!gait.jumped);
    assert_eq!(gait.feet.len(), 1);
    assert_eq!(gait.feet[0].support, "@preview");
    assert!((gait.feet[0].target[1] - 0.22).abs() < 1e-5);
}

#[test]
fn interpolation_follows_a_rotating_support_in_its_own_frame() {
    let db = MotionIndex::new(&Motion::from([(
        "cycle".into(),
        clip(Gait::Cycle, 0., [0., 1.]),
    )]))
    .unwrap();
    let mut pose = Presentation {
        translation: [1., 0., 0.],
        seconds: 0.4,
        clip: Some("cycle".into()),
        animation: Some(locomotion()),
        ..Default::default()
    };
    pose.animation
        .as_mut()
        .unwrap()
        .locomotion
        .as_mut()
        .unwrap()
        .request
        .mode = SearchMode::Manual;
    db.preview(&mut pose, Mat4::from_translation(Vec3::X), 1., 0.)
        .unwrap();
    let old = pose.animation.unwrap().locomotion.unwrap();
    let mut next = old.clone();
    let turn = Quat::from_rotation_y(PI * 0.5);
    let p = &mut next.feet[0];
    p.carry(Vec3::Z, turn, 1.);
    assert!(Vec3::from_array(p.anchor).distance(Vec3::Z + turn * Vec3::from_array(p.local)) < 1e-6);
    p.contact = false;
    p.weight = 0.75;
    next.interpolate(&old, 0.5);
    let p = &next.feet[0];
    assert_eq!(p.weight, 0.875);
    let world = Vec3::from_array(p.anchor);
    let expected = Vec3::Z * 0.5 + Quat::from_rotation_y(PI * 0.25) * Vec3::from_array(p.local);
    assert!(world.distance(expected) < 1e-5);
    assert!(Vec3::from_array(p.local).distance(p.to_local(world)) < 1e-5);
    assert!(Vec3::from_array(p.target).distance(world + Vec3::Y * 0.08) < 1e-5);
}

#[test]
fn graph_and_match_respect_start_stop_turn_and_finite_action_intent() {
    let turn = |direction: i32| {
        let mut c = clip(Gait::Turn, 0., [0., 0.]);
        for (i, s) in c
            .locomotion
            .as_mut()
            .unwrap()
            .samples
            .iter_mut()
            .enumerate()
        {
            s.path[2] = direction * i as i32 * 80;
        }
        c
    };
    let db = MotionIndex::new(&Motion::from([
        ("idle".into(), clip(Gait::Idle, 0., [0., 0.])),
        ("start".into(), clip(Gait::Start, 0., [0., 0.5])),
        ("cycle".into(), clip(Gait::Cycle, 0., [0., 1.])),
        ("stop".into(), clip(Gait::Stop, 0., [0., 0.5])),
        ("left".into(), turn(-1)),
        ("right".into(), turn(1)),
        ("jump".into(), clip(Gait::Action, 0., [0., 0.])),
    ]))
    .unwrap();
    for mode in [SearchMode::Match, SearchMode::Graph] {
        let mut q = LocomotionRequest {
            mode,
            velocity: Some([0., 0., 1.]),
            ..Default::default()
        };
        let choose = |q: &LocomotionRequest, c: &str, t| db.select(q, Some(c), t, 1.).unwrap();
        assert_eq!(choose(&q, "idle", 0.4).reason, "start");
        assert_eq!(choose(&q, "start", 0.37).reason, "continue");
        assert_eq!(choose(&q, "start", 1.).clip, "cycle");
        q.velocity = None;
        assert_eq!(choose(&q, "cycle", 0.3).reason, "stop");
        assert_eq!(choose(&q, "stop", 1.).clip, "idle");
        q.facing = Some([-1., 0.]);
        assert_eq!(choose(&q, "idle", 0.4).clip, "left");
        q.facing = Some([1., 0.]);
        assert_eq!(choose(&q, "idle", 0.4).clip, "right");
        q.action = Some("jump".into());
        assert_eq!(choose(&q, "idle", 0.7).clip, "jump");
        assert_eq!(choose(&q, "jump", 0.42).seconds, 0.42);
        q.action = Some("typo".into());
        assert!(db.select(&q, Some("idle"), 0.4, 1.).is_err());
    }
}

#[test]
fn incomplete_clip_sets_do_not_cycle_in_place_or_repeatedly_brake() {
    let mut set = Motion::from([("walk".into(), clip(Gait::Cycle, 0., [0., 1.]))]);
    let idle = LocomotionRequest::default();
    let db = MotionIndex::new(&set).unwrap();
    let hold = db.select(&idle, Some("walk"), 0.61, 1.).unwrap();
    assert_eq!(
        (hold.reason.as_str(), hold.rate, hold.seconds, hold.jump),
        ("stationary", 0., 0.61, false)
    );
    let moving = LocomotionRequest {
        velocity: Some([0., 0., 1.]),
        ..Default::default()
    };
    assert_eq!(db.select(&moving, Some("walk"), 0.61, 0.).unwrap().rate, 1.);
    set.insert("brake".into(), clip(Gait::Stop, 0., [0., 0.5]));
    let db = MotionIndex::new(&set).unwrap();
    let start = db.select(&idle, Some("walk"), 0.61, 1.).unwrap();
    assert_eq!(start.clip, "brake");
    let stopped = db.select(&idle, Some("brake"), 1.01, 1.).unwrap();
    assert_eq!(
        (stopped.clip.as_str(), stopped.rate, stopped.jump),
        ("brake", 0., false)
    );
    assert_eq!(
        db.select(&moving, Some("brake"), 1.01, 0.).unwrap().clip,
        "walk"
    );
}

#[test]
fn motion_matching_inertialize_cut_replaces_double_blend_and_replays() {
    let tracks = Motion::from([
        ("idle".into(), clip(Gait::Idle, 0., [0., 0.])),
        ("walk".into(), clip(Gait::Cycle, 0., [0., 1.2])),
    ]);
    let mut p = crate::fixtures::example();
    p.game.play = Some(crate::Play::default());
    p.game.terrain = Some(crate::Terrain::default());
    p.kits.clear();
    p.game.requirements.clear();
    p.scene = serde_json::from_value(json!({"schema":1,"scene":p.game.scene,"entities":[
        {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
        {"id":"actor","name":"Actor","components":{"Driver":{},"Visual":{"kind":"model","asset":"rig","clip":"idle"}}}
    ]})).unwrap();
    p.assets.insert(
        "rig".into(),
        serde_json::from_value(json!({"format":"model","source":"rig.model","license":"Test","digest":"test","settings":{"motion":tracks}})).unwrap(),
    );
    let src = r#"function step(f){
        const v=f.tick<10?[0,0,0]:[0,0,1.2]
        return {actors:{actor:{animation:{locomotion:{enabled:true,mode:"match",transitionMode:"inertialize",fade:0.2,velocity:v,grounded:false}}}}}
    } return {step}"#;
    p.scripts.insert(p.game.rules.clone(), src.into());
    let mut run = crate::Run::new(&p, &crate::cook_rules(src).unwrap(), 119, 0).unwrap();
    run.advance(12).unwrap();
    let anim = run.state.play.as_ref().unwrap().poses["actor"].animation.as_ref().unwrap();
    assert_eq!(run.state.play.as_ref().unwrap().poses["actor"].clip.as_deref(), Some("walk"));
    assert!(anim.transition.is_none(), "inertialize must not keep a crossfade transition");
    assert!(anim.inertialize.is_some(), "expected active inertialize decay");
    assert_eq!(anim.locomotion.as_ref().unwrap().decision.as_ref().unwrap().transition_mode, TransitionMode::Inertialize);
    let saved = run.recording();
    run.advance(25).unwrap();
    assert!(run.state.play.as_ref().unwrap().poses["actor"].animation.as_ref().unwrap().inertialize.is_none());
    let digest = run.state.digest();
    run.seek(8).unwrap();
    run.advance(29).unwrap();
    assert_eq!(run.state.digest(), digest);
    run.restore(&saved).unwrap();
    run.advance(25).unwrap();
    assert_eq!(run.state.digest(), digest);

    // A contact that follows the clip's joint takes the share of each clip
    // with the pose, through a fade, a cut and the frames between ticks.
    let mut follower = p.clone();
    follower.assets.get_mut("rig").unwrap().settings["motion"]["walk"]["locomotion"]["followJoint"] = json!([1., 0.5]);
    for mode in ["blend", "inertialize"] {
        let src = src.replace("inertialize", mode).replace("grounded:false", "grounded:true");
        let trace = |p: &mut crate::Project| {
            p.scripts.insert(p.game.rules.clone(), src.clone());
            let mut run = crate::Run::new(p, &crate::cook_rules(&src).unwrap(), 119, 0).unwrap();
            (0..40).map(|_| {
                run.advance(1).unwrap();
                run.state.play.as_ref().unwrap().poses["actor"].animation.as_ref().unwrap().locomotion.clone().unwrap()
            }).collect::<Vec<_>>()
        };
        let (rigid, followed) = (trace(&mut p), trace(&mut follower));
        assert!(!serde_json::to_string(&rigid).unwrap().contains("followJoint"));
        for (foot, full) in [("left", 1.), ("right", 0.5)] {
            let share = |g: &Locomotion| g.feet.iter().find(|p| p.foot.node == foot).map(|p| p.follow_joint);
            let seen = followed.iter().map(|g| share(g)).collect::<Vec<_>>();
            assert!(seen[..9].iter().flatten().all(|&v| v == 0.) && seen[30..].iter().flatten().all(|&v| v == full), "{seen:?}");
            assert!(seen.iter().flatten().any(|&v| v == full), "{mode} {foot} {seen:?}");
            for (i, w) in seen.windows(2).enumerate() {
                if let [Some(a), Some(b)] = w {
                    assert!((b - a).abs() < 0.13, "{mode} {foot} {i}: {seen:?}");
                    let mut half = followed[i + 1].clone();
                    half.interpolate(&followed[i], 0.5);
                    let same = |g: &Locomotion| g.feet.iter().find(|p| p.foot.node == foot).map(|p| p.since);
                    if same(&followed[i]) == same(&followed[i + 1]) {
                        assert!((share(&half).unwrap() - (a + b) / 2.).abs() < 1e-6);
                    }
                }
            }
        }
    }

    // A sole that rises off its anchor keeps it under maxSlide. One that slides does not.
    for (limits, held) in [("maxPin:.022", [false, false]), ("maxPin:.22", [true, true]), ("maxPin:.22,maxSlide:.022", [true, false]), ("maxPin:.05,maxSlide:.22", [true, false])] {
        let src = format!("return {{step(f){{const at=[f.tick>=20?.04:0,f.tick>=10?.04:0,0];
            return {{actors:{{actor:{{translation:at,clip:'idle',seconds:.25,animation:{{rate:0,locomotion:{{mode:'manual',{limits}}}}}}}}}}}}}}}");
        p.scripts.insert(p.game.rules.clone(), src.clone());
        let mut run = crate::Run::new(&p, &crate::cook_rules(&src).unwrap(), 119, 0).unwrap();
        let mut since = |ticks| {
            run.advance(ticks).unwrap();
            let feet = &run.state.play.as_ref().unwrap().poses["actor"].animation.as_ref().unwrap().locomotion.as_ref().unwrap().feet;
            assert!(feet.len() == 1 && feet[0].contact, "{limits}: {feet:?}");
            feet[0].since
        };
        let planted = since(9);
        assert_eq!([since(6) == planted, since(10) == planted], held, "{limits}");
        if held[1] {
            continue;
        }
        // A renewed pin keeps its weight and slides from the old anchor to the sole.
        run.advance(40).unwrap();
        let mut gait = |tick| {
            run.seek(tick).unwrap();
            run.state.play.as_ref().unwrap().poses["actor"].animation.as_ref().unwrap().locomotion.clone().unwrap()
        };
        let [old, new, last] = [19, 20, 40].map(&mut gait);
        let [a, b, c] = [&old, &new, &last].map(|g| g.feet[0].anchor[0]);
        assert_eq!([new.feet[0].weight, new.feet[0].landed.unwrap() as f32], [1., old.feet[0].landed.unwrap_or(old.feet[0].since) as f32]);
        assert!(b - a > 0.01 && b - a < 0.013 && (c - a - 0.04).abs() < 1e-3, "{limits}: {a} {b} {c}");
        assert!(last.feet[0].settle.is_none());
        for (t, x, w) in [(0., a, old.feet[0].weight), (1., b, 1.)] {
            let mut seen = new.clone();
            seen.interpolate(&old, t);
            assert!((seen.feet[0].anchor[0] - x).abs() < 1e-5 && seen.feet[0].weight == w, "{limits}: {seen:?}");
        }
    }
}

#[test]
fn locomotion_supports_up_to_16_feet_and_64_landmarks_without_shift_overflow() {
    let feet = (0..12)
        .map(|i| Foot {
            root: format!("hip_{i}"),
            joint: format!("knee_{i}"),
            node: format!("foot_{i}"),
            toe: None,
            sole: [0., -0.05, 0.],
            up: [0., 1., 0.],
            forward: [0., 0., 1.],
            height: 0.1,
        })
        .collect::<Vec<_>>();
    let features = (0..8).map(|i| format!("landmark_{i}")).collect::<Vec<_>>();
    let points = 1 + feet.len() + features.len(); // 21 > old 16 cap
    let rig = GaitRig { pelvis: "pelvis".into(), feet, features };
    let samples = (0..6)
        .map(|k| GaitSample {
            path: [0, k * 100, 0],
            pose: vec![[0, 1000, 0]; points],
            contacts: 0xAA,
        })
        .collect::<Vec<_>>();
    let clip = MotionClip {
        seconds: 1.0,
        markers: vec![],
        root: vec![],
        locomotion: Some(GaitTrack {
            kind: Gait::Cycle,
            looping: true,
            rig,
            follow_joint: vec![],
            samples,
        }),
    };
    let tracks = Motion::from([("crawl".into(), clip)]);
    let index = MotionIndex::new(&tracks).unwrap();
    for foot in 0..12 {
        let (_, contact) = index.clips["crawl"].sole(foot, 0.25);
        assert_eq!(contact, foot < 8 && (0xAAu32 & (1 << foot)) != 0);
    }
}
