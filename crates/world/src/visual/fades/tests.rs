use super::*;
use crate::visual::{
    AnimationChange, Ik,
    evaluator::{Channel, Clip, Curve, Key, Local, MorphTarget, Node, Path, Playback, Pose, Rig},
};
use glam::{Mat4, Quat, Vec3};
use serde_json::json;

fn fixture() -> (Rig, Vec<Key>) {
    let mut rig = Rig::default();
    let mut keys = Vec::new();
    for (name, parent, offset) in [
        ("root", None, [0., 0., 0.]),
        ("shoulder", Some(0), [0., 1.5, 0.]),
        ("elbow", Some(1), [0.45, 0., 0.]),
        ("hand", Some(2), [0.45, 0., 0.]),
        ("hip", Some(0), [0., 0.8, 0.]),
        ("knee", Some(4), [0., -0.5, 0.]),
        ("foot", Some(5), [0., -0.5, 0.]),
    ] {
        rig.nodes.push(Node {
            name: name.into(),
            parent,
            rest: Local {
                translation: offset,
                ..Default::default()
            },
            ..Default::default()
        });
    }
    rig.morphs.insert(
        0,
        vec![MorphTarget {
            name: "open".into(),
            weight: 0.,
            wrinkle: [0.; 4],
        }],
    );
    for (name, x) in [
        ("rest", 0.1),
        ("reach", -0.15),
        ("turn", 0.06),
        ("return", -0.07),
    ] {
        let mut channels = Vec::new();
        for path in [Path::Translation, Path::Rotation, Path::Weights(0)] {
            channels.push(Channel {
                node: 0,
                path,
                curve: Curve::Linear,
                first: keys.len() as u32,
                count: 2,
            });
            for time in [0., 1.] {
                let v = x * (1. - time * 0.5);
                let value = match path {
                    Path::Translation => [v, 0., 0., 0.],
                    Path::Rotation => Quat::from_rotation_y(v * 2.).to_array(),
                    _ => [v * 2. + 0.5, 0., 0., 0.],
                };
                keys.push(Key { time, value });
            }
        }
        rig.clips.push(Clip {
            name: name.into(),
            length: 1.,
            channels,
        });
    }
    rig.validate(&keys).unwrap();
    (rig, keys)
}
fn contact_pose() -> Presentation {
    let animation = Animation {
        fade: 0.175,
        ik: vec![
            Ik {
                root: "shoulder".into(),
                joint: "elbow".into(),
                end: "hand".into(),
                target: [0.42, 1.25, 0.2],
                pole: Some([0., 1., -1.]),
                weight: 1.,
            },
            Ik {
                root: "hip".into(),
                joint: "knee".into(),
                end: "foot".into(),
                target: [-0.09, 0., 0.01],
                pole: Some([0., 0., 1.]),
                weight: 1.,
            },
        ],
        ..Default::default()
    };
    Presentation {
        clip: Some("rest".into()),
        animation: Some(animation),
        ..Default::default()
    }
}
fn evaluate(rig: &Rig, keys: &[Key], p: &Presentation) -> [f32; 3] {
    let mut pose = Pose::default();
    let stats = rig.controlled(
        keys,
        Playback {
            clip: rig.clip_index(p.clip.as_ref().unwrap()),
            seconds: p.seconds,
            speed: 1.,
            looping: true,
            model: Mat4::IDENTITY,
            animation: p.animation.as_ref(),
        },
        &mut pose,
    );
    assert_eq!(stats.ik, 2);
    assert_eq!(
        stats.fades,
        p.animation
            .as_ref()
            .map_or(0, |a| a.history.len() + usize::from(a.transition.is_some()))
    );
    let a = p.animation.as_ref().unwrap();
    for (node, ik) in [3, 6].into_iter().zip(&a.ik) {
        let error = pose.world[node]
            .w_axis
            .truncate()
            .distance(Vec3::from_array(ik.target));
        assert!(error < 0.000025, "{} missed by {error} m", ik.end);
    }
    let root = pose.world[0];
    let x = root.w_axis.x;
    let morph = pose.weights(Some(0))[0];
    assert!((morph - (x * 2. + 0.5)).abs() < 0.000002);
    [x, root.z_axis.x, morph]
}
fn near(a: [f32; 3], b: [f32; 3]) {
    assert!(
        a.into_iter().zip(b).all(|(x, y)| (x - y).abs() < 0.000002),
        "{a:?} != {b:?}"
    );
}
fn change(p: &mut Presentation, name: &str) {
    p.animate(Some(name.into()), None, None).unwrap()
}

#[test]
fn interruption_keeps_subframes_morphs_and_both_contacts() {
    let (rig, keys) = fixture();
    let sample = |p: &Presentation| evaluate(&rig, &keys, p);
    let mut p = contact_pose();
    p.advance_animation();
    change(&mut p, "reach");
    for _ in 0..3 {
        p.advance_animation();
    }
    let old = p.clone();
    p.advance_animation();
    let reference = p.clone();
    change(&mut p, "turn");
    for t in [0., 0.125, 0.5, 0.99, 1.] {
        near(
            sample(&p.sample(&old, t)),
            sample(&reference.sample(&old, t)),
        );
    }
    for _ in 0..11 {
        let old = p.clone();
        p.advance_animation();
        near(sample(&old), sample(&p.sample(&old, 0.)));
        sample(&p.sample(&old, 0.5));
    }
    let serialized = serde_json::to_value(&p).unwrap();
    assert!(serialized["animation"].get("history").is_none());
    assert!(serialized["animation"].get("transition").is_none());
    assert_ne!(sample(&old)[0], sample(&p)[0]);
}
#[test]
fn smooth_interruption_replays_under_repeated_preemption_and_pressure() {
    let (rig, keys) = fixture();
    let mut p = contact_pose();
    // Use a fade longer than MAX_PRIOR ticks so repeated preemption genuinely
    // saturates and compacts the prior fade buffer before entries expire.
    p.animation.as_mut().unwrap().fade = 0.75;
    let mut checkpoint = vec![];
    let mut expected = vec![];
    let step = |p: &mut Presentation, i: usize| {
        p.advance_animation();
        let old = evaluate(&rig, &keys, p);
        change(p, ["return", "reach", "turn", "rest"][i % 4]);
        let next = evaluate(&rig, &keys, p);
        let peak = (next[0] - old[0]).abs();
        // A single isolated interruption carries the complete blend. At
        // the cap, the least influential source is folded into its neighbor.
        if i <= MAX_PRIOR {
            near(old, next)
        }
        assert!(peak < 0.0075, "compaction moved root by {peak} m at step {i}");
        assert_eq!(
            p.animation.as_ref().unwrap().history.len(),
            i.min(MAX_PRIOR)
        );
        next
    };
    for i in 0..512 {
        if i == 217 {
            checkpoint = serde_json::to_vec(&p).unwrap();
        }
        expected.push(step(&mut p, i));
    }
    let mut restored: Presentation = serde_json::from_slice(&checkpoint).unwrap();
    for (i, pose) in expected.into_iter().enumerate().skip(217) {
        assert_eq!(step(&mut restored, i), pose);
    }
    assert_eq!(restored, p);
    let mut corrupted = serde_json::to_value(&p).unwrap();
    let items = corrupted["animation"]["history"].as_array_mut().unwrap();
    items.push(items[0].clone());
    assert!(serde_json::from_value::<Presentation>(corrupted).is_err());
    assert!(serde_json::from_value::<AnimationChange>(json!({"history":[]})).is_err());
    p.animate(
        Some("restored".into()),
        None,
        Some(serde_json::from_value(json!({"fade":0})).unwrap()),
    )
    .unwrap();
    let a = p.animation.unwrap();
    assert!(a.history.is_empty() && a.transition.is_none());
}

#[test]
fn interrupted_root_displacement_follows_pose_without_replaying_old_markers() {
    use super::super::{Binding, Marker, Motion, MotionClip, Timelines};
    let mut motion = Motion::default();
    for (name, distance) in [("rest", 1.), ("reach", 3.), ("turn", 4.)] {
        motion.insert(
            name.into(),
            MotionClip {
                seconds: 1.,
                markers: vec![Marker {
                    name: name.into(),
                    time: 0.,
                }],
                root: vec![[0.; 3], [distance, 0., 0.]],
                ..Default::default()
            },
        );
    }
    let mut clocks = Timelines::default();
    clocks.clips.insert("rig".into(), motion);
    clocks.actors.insert(
        "owner".into(),
        Binding {
            asset: "rig".into(),
            offset: Vec3::ZERO,
            scale: Vec3::ONE,
            rotation: Quat::IDENTITY,
            speed: 1.,
            looping: true,
        },
    );
    let mut p = contact_pose();
    change(&mut p, "reach");
    for _ in 0..3 {
        p.advance_animation();
    }
    let old = p.clone();
    p.advance_animation();
    let mut original = json!({});
    clocks
        .decorate("owner", &mut original, Some(&old), &p)
        .unwrap();
    change(&mut p, "turn");
    let mut interposed = json!({});
    clocks
        .decorate("owner", &mut interposed, Some(&old), &p)
        .unwrap();
    assert_eq!(interposed["rootDelta"], original["rootDelta"]);
    assert_eq!(interposed["markers"], json!(["turn"]));
    let before = p.clone();
    p.advance_animation();
    clocks
        .decorate("owner", &mut interposed, Some(&before), &p)
        .unwrap();
    assert_eq!(interposed["markers"], json!([]));
    clocks
        .decorate("owner", &mut interposed, Some(&p), &p)
        .unwrap();
    assert_eq!(interposed["rootDelta"], json!([0., 0., 0.]));
}
