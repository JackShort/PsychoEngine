use super::super::{
    Animation, Ik,
    evaluator::{Node, Playback, Pose, Rig},
};
use super::*;
use crate::plugin::entity_key as key;
use glam::Mat4;

fn rig() -> Rig {
    let mut nodes = vec![];
    for (name, parent, offset) in [
        ("hip", None, Vec3::ZERO),
        ("arm", Some(0), Vec3::Y),
        ("elbow", Some(1), Vec3::X),
        ("wrist", Some(2), Vec3::X),
    ] {
        nodes.push(Node {
            name: name.into(),
            parent,
            rest: Local {
                translation: offset.to_array(),
                ..Default::default()
            },
            matrix: None,
        });
    }
    nodes.push(Node {
        name: "socket.grip".into(),
        parent: Some(3),
        matrix: Some(Mat4::from_translation(Vec3::Z * 0.2).to_cols_array()),
        ..Default::default()
    });
    Rig {
        nodes,
        ..Default::default()
    }
}
fn control(y: f32, weight: f32) -> Influence {
    Influence {
        owner: key("left"),
        target: Local {
            translation: [0., y, 0.],
            ..Default::default()
        },
        weights: [weight, 0., 0.],
    }
}
fn sample(animation: Option<&Animation>, blend: Blend<'_>) -> Pose {
    let mut pose = Pose::default();
    let playback = Playback {
        clip: None,
        seconds: 0.,
        speed: 1.,
        looping: true,
        model: Mat4::IDENTITY,
        animation,
    };
    let stats = rig().controlled_staged(&[], playback, &mut pose, blend);
    assert_eq!(stats.ik, usize::from(animation.is_some() && !blend.base));
    pose
}
fn point(pose: &Pose, index: usize) -> Vec3 {
    pose.world[index].w_axis.truncate()
}

#[test]
fn insertion_order_moves_pelvis_and_wrist_around_real_chain_ik() {
    let target = Vec3::new(1., 1.75, 0.2);
    let ik = Ik {
        root: "arm".into(),
        joint: "elbow".into(),
        end: "wrist".into(),
        target: target.to_array(),
        pole: Some([0., 0., 1.]),
        ..Default::default()
    };
    let a = Animation {
        ik: vec![ik],
        ..Default::default()
    };
    let base = sample(Some(&a), Blend::exact(None, true));
    let core = sample(Some(&a), Blend::default());
    assert_eq!(point(&base, 3), Vec3::new(2., 1., 0.));
    assert!(point(&core, 3).distance(target) < 1.0e-5);
    let mut edits = Layers::default();
    edits.before.insert(0, control(0.4, 0.5));
    let first = sample(Some(&a), Blend::exact(Some(&edits), false));
    assert_eq!(point(&first, 0).y, 0.2);
    assert!(point(&first, 3).distance(target) < 1.0e-5);
    edits.before.clear();
    edits.after.insert(0, control(0.4, 0.5));
    let last = sample(Some(&a), Blend::exact(Some(&edits), false));
    assert_eq!(point(&last, 0).y, 0.2);
    assert!(point(&last, 3).distance(target + Vec3::Y * 0.2) < 1.0e-5);
    assert!(point(&last, 4).distance(point(&core, 4) + Vec3::Y * 0.2) < 1.0e-5);
    assert_ne!(point(&first, 4), point(&last, 4));
}

#[test]
fn sparse_interpolation_respects_weight_changes_and_release() {
    let mut history = History::default();
    let entity = key("pilot");
    let part = key("Visual");
    let asset = key("guide");
    let mut before = Layers {
        tick: 30,
        asset,
        ..Default::default()
    };
    before.before.insert(0, control(3., 0.25));
    let mut now = Layers {
        tick: 31,
        asset,
        ..Default::default()
    };
    now.before.insert(0, control(2., 0.75));
    history
        .previous
        .entry(entity)
        .or_default()
        .insert(part, before);
    history.current.entry(entity).or_default().insert(part, now);
    let y = |history: &History, t: f32| {
        point(&sample(None, history.blend(entity, part, asset, t)), 0).y
    };
    assert_eq!(y(&history, 0.), 0.75);
    assert_eq!(y(&history, 0.5), 1.125);
    assert_eq!(y(&history, 1.), 1.5);
    assert!(!history.blend(entity, part, asset + 1, 1.).active());
    let restored: History =
        serde_json::from_str(&serde_json::to_string(&history).unwrap()).unwrap();
    assert_eq!(restored, history);
    let mut freeze = crate::Locks::default();
    freeze.actors.insert("pilot".into());
    history.advance(&freeze);
    assert_eq!(y(&history, 0.5), 1.5);
    assert_eq!(history.current[&entity][&part].tick, 31);
    history.advance(&Default::default());
    assert_eq!(y(&history, 0.), 1.5);
    assert_eq!(y(&history, 0.5), 0.75);
    assert_eq!(y(&history, 1.), 0.);
    history.advance(&Default::default());
    assert!(history.is_empty());
}

#[test]
fn shortest_path_and_scale_are_independent_of_translation() {
    let q = Quat::from_rotation_y(0.75);
    let make = |r: Quat| Influence {
        target: Local {
            rotation: r.to_array(),
            translation: [1., 2., 3.],
            scale: [1.6, 2.0, 0.5],
        },
        owner: 7,
        weights: [0., 1., 0.5],
    };
    let mut local = Local::default();
    mix(&mut local, Some(&make(q)), Some(&make(-q)), 0.5);
    assert_eq!(local.translation, [0.; 3]);
    assert_eq!(local.scale, [1.3, 1.5, 0.75]);
    assert!(Quat::from_array(local.rotation).dot(q).abs() > 0.99999);
}
