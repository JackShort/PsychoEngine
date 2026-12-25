use super::*;
use crate::kernel::{
    model::{Model, Part, Skeleton},
    organic::{blend, tests::{ball, rod}},
    doc::Axis,
};
use glam::DQuat;
use std::{collections::BTreeMap, sync::Arc};

fn bone(name: &str, parent: Option<usize>, head: [f64; 3], tail: [f64; 3]) -> Bone {
    Bone { name: name.into(), parent, head: head.into(), tail: tail.into() }
}
/// A body with an arm to each side, bent in the middle.
fn figure() -> (Solid, Vec<Bone>) {
    let (body, arms) = (ball(0.12, [0.; 3]), rod(0.035, 0.9, Axis::X, [0.; 3]));
    let solid = blend(&[&body, &arms], &[], 0.03, None).unwrap();
    let bones = vec![
        bone("body", None, [0., -0.08, 0.], [0., 0.08, 0.]),
        bone("arm_r", Some(0), [0.09, 0., 0.], [0.27, 0., 0.]),
        bone("fore_r", Some(1), [0.27, 0., 0.], [0.44, 0., 0.]),
        bone("arm_l", Some(0), [-0.09, 0., 0.], [-0.27, 0., 0.]),
        bone("fore_l", Some(3), [-0.27, 0., 0.], [-0.44, 0., 0.]),
    ];
    (solid, bones)
}
fn share(w: &Influences, bone: u16) -> f64 {
    w.iter().filter(|e| e.0 == bone).map(|e| f64::from(e.1)).sum()
}
fn model(solid: Solid, bones: Vec<Bone>, bound: &Bound) -> Model {
    let part = Part { solid: Arc::new(solid), ..crate::kernel::check::fixtures::part("body", Solid::default()) };
    let skeleton = Skeleton { bones, weights: BTreeMap::from([(0, bound.weights.clone())]), ..Skeleton::default() };
    Model { parts: vec![part], skeleton: Some(skeleton), ..Model::default() }
}

#[test]
fn weights_add_up_run_smoothly_and_match_on_both_sides() {
    let (solid, bones) = figure();
    let b = skin(std::slice::from_ref(&solid), &bones, &[None; 5]).remove(0);
    assert_eq!(b.weights.len(), solid.points.len());
    assert!(b.loose.is_empty());
    for w in &b.weights {
        assert!((w.iter().map(|e| e.1).sum::<f32>() - 1.).abs() < 1e-5 && w.iter().all(|e| (0. ..=1.).contains(&e.1)));
    }
    // Mid bone is all its own, the elbow is shared, and the far arm has no say.
    for (p, w) in solid.points.iter().zip(&b.weights) {
        if (0.33..0.42).contains(&p.x) {
            assert!(share(w, 2) > 0.9, "{p}: {w:?}");
        }
        if (p.x - 0.27).abs() < 0.004 {
            assert!((share(w, 1) - 0.5).abs() < 0.12, "{p}: {w:?}");
        }
        if p.x > 0.13 {
            assert!(share(w, 3) + share(w, 4) < 0.02, "{p}: {w:?}");
        }
    }
    for t in &solid.triangles {
        for k in 0..3 {
            let (i, j) = (t[k] as usize, t[(k + 1) % 3] as usize);
            let far = solid.points[i].distance(solid.points[j]);
            let jump: f64 = (0..5).map(|n| (share(&b.weights[i], n) - share(&b.weights[j], n)).abs()).sum::<f64>() / 2.;
            assert!(jump < 0.05 + far * 18., "{jump} over {far} at {}", solid.points[i]);
        }
    }
    // Both arms alike, read at mirrored places on the surface.
    // Close ones only, for weights change by a hundredth every half millimetre.
    let (mut worst, mut pairs) = (0f64, 0);
    for (i, p) in solid.points.iter().enumerate().filter(|(_, p)| p.x > 0.) {
        let flip = *p * DVec3::new(-1., 1., 1.);
        let j = (0..solid.points.len()).min_by(|&a, &b| solid.points[a].distance(flip).total_cmp(&solid.points[b].distance(flip))).unwrap();
        if solid.points[j].distance(flip) < 0.001 {
            pairs += 1;
            let off = (share(&b.weights[i], 2) - share(&b.weights[j], 4)).abs();
            worst = worst.max(off);
        }
    }
    assert!(worst < 0.05 && pairs > 50, "{worst} in {pairs} pairs");
}
#[test]
fn a_bent_elbow_keeps_its_volume() {
    let (solid, bones) = figure();
    let b = skin(std::slice::from_ref(&solid), &bones, &[None; 5]).remove(0);
    let m = model(solid.clone(), bones, &b);
    let mut kept = vec![];
    for degrees in [0f64, 45., 90.] {
        let bent = pose(&m, &BTreeMap::from([("fore_r".to_string(), DQuat::from_rotation_z(degrees.to_radians()))]));
        // Only the bent arm, so the body does not hide a loss.
        let s = &bent.parts[0].solid;
        assert!(s.closure().is_closed());
        kept.push(solid.volume() - s.volume());
    }
    let elbow = std::f64::consts::PI * 0.035f64.powi(2) * 0.14;
    println!("lost at 45 and 90 degrees, as a share of the elbow: {:.3} {:.3}", kept[1] / elbow, kept[2] / elbow);
    assert!(kept[0].abs() < 1e-8 && kept[1] / elbow < 0.1 && kept[2] / elbow < 0.25);
}
#[test]
fn a_hand_beside_the_hip_does_not_pull_on_it() {
    // Two separate uprights, close together, joined far above.
    let parts = [rod(0.05, 1., Axis::Y, [0.; 3]), rod(0.03, 1., Axis::Y, [0.105, 0., 0.]), rod(0.03, 0.12, Axis::X, [0.05, 0.47, 0.])];
    let solid = crate::kernel::csg::union(&parts.iter().collect::<Vec<_>>()).unwrap();
    let bones = vec![bone("leg", None, [0., 0.45, 0.], [0., -0.45, 0.]), bone("arm", Some(0), [0.105, 0.45, 0.], [0.105, 0.2, 0.]), bone("hand", Some(1), [0.105, 0.2, 0.], [0.105, -0.45, 0.])];
    let b = skin(std::slice::from_ref(&solid), &bones, &[None; 3]).remove(0);
    for (p, w) in solid.points.iter().zip(&b.weights).filter(|(p, _)| p.y < 0.1) {
        let leg = share(w, 0);
        assert!(if p.x < 0.06 { leg > 0.98 } else { leg < 0.02 }, "{p}: {w:?}");
    }
}
#[test]
fn a_radius_limits_a_bone_and_far_skin_is_reported() {
    let (solid, bones) = figure();
    let free = skin(std::slice::from_ref(&solid), &bones[..1], &[None]).remove(0);
    assert!(free.loose.is_empty() || free.loose.iter().all(|&i| solid.points[i as usize].x.abs() > 0.1));
    let tight = skin(std::slice::from_ref(&solid), &bones[..1], &[Some(0.14)]).remove(0);
    let out = |i: &u32| solid.points[*i as usize].x.abs();
    assert!(tight.loose.len() > 50 && tight.loose.iter().map(out).fold(1., f64::min) > 0.14);
    assert!(solid.points.iter().enumerate().filter(|(_, p)| p.x.abs() > 0.25).all(|(i, _)| tight.loose.contains(&(i as u32))));
    // With arms of their own, a small radius on the body keeps it out of them.
    let b = skin(std::slice::from_ref(&solid), &bones, &[Some(0.1), None, None, None, None]).remove(0);
    for (p, w) in solid.points.iter().zip(&b.weights).filter(|(p, _)| p.x.abs() > 0.151) {
        assert!(share(w, 0) < 1e-6, "{p}: {w:?}");
    }
}
#[test]
fn skinning_is_the_same_every_time() {
    let (solid, bones) = figure();
    let run = || skin(std::slice::from_ref(&solid), &bones, &[None; 5]);
    let few = rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap().install(run);
    assert!(run() == few);
}
#[test]
fn a_belt_stays_on_the_hips_when_a_thigh_swings() {
    // The belt's side is nearer to the thigh's joint than to the hips' bone.
    let trunk = blend(&[&rod(0.15, 0.4, Axis::Y, [0., 0.7, 0.]), &rod(0.07, 0.5, Axis::Y, [0.08, 0.27, 0.]), &rod(0.07, 0.5, Axis::Y, [-0.08, 0.27, 0.])], &[], 0.03, None).unwrap();
    let belt = rod(0.165, 0.05, Axis::Y, [0., 0.6, 0.]);
    let bones = vec![
        bone("hips", None, [0., 0.5, 0.], [0., 0.62, 0.]),
        bone("spine", Some(0), [0., 0.62, 0.], [0., 0.9, 0.]),
        bone("thigh_r", Some(0), [0.08, 0.5, 0.], [0.08, 0.05, 0.]),
        bone("thigh_l", Some(0), [-0.08, 0.5, 0.], [-0.08, 0.05, 0.]),
    ];
    let b = skin(&[trunk.clone(), belt], &bones, &[None; 4]);
    let pull = |w: &Influences| share(w, 2) + share(w, 3);
    let worst = b[1].weights.iter().map(pull).fold(0., f64::max);
    println!("a thigh's largest share of the belt: {worst:.3}");
    assert!(worst < 0.12, "{worst}");
    let leg = trunk.points.iter().zip(&b[0].weights).filter(|(p, _)| p.y < 0.3).map(|(_, w)| pull(w));
    assert!(leg.fold(1., f64::min) > 0.95);
}
/// A leg that hangs from the hips, its knee a little forward.
fn leg() -> Vec<Bone> {
    vec![
        bone("hips", None, [0., 1., 0.], [0., 1.2, 0.]),
        bone("thigh", Some(0), [0.1, 0.9, 0.], [0.1, 0.5, -0.02]),
        bone("shin", Some(1), [0.1, 0.5, -0.02], [0.1, 0.1, 0.]),
        bone("foot", Some(2), [0.1, 0.1, 0.], [0.1, 0.03, -0.15]),
    ]
}
/// Where the head and tail of each bone are in a pose.
fn posed(bones: &[Bone], wanted: serde_json::Value) -> crate::kernel::fault::Result<Vec<[DVec3; 2]>> {
    let turns = goal::bends(bones, &serde_json::from_value(wanted).unwrap())?;
    let m = Model { skeleton: Some(Skeleton { bones: bones.to_vec(), ..Skeleton::default() }), ..Model::default() };
    Ok(pose(&m, &turns).skeleton.unwrap().bones.iter().map(|b| [b.head, b.tail]).collect())
}
#[test]
fn a_reach_puts_the_end_of_two_bones_at_a_place() {
    use serde_json::json;
    let bones = leg();
    for (hips, to, pole) in [
        ([0., 0., 0.], [0.1, 0.3, -0.2], [0., 0., -1.]),
        ([20., -30., 10.], [0.3, 0.4, 0.1], [1., 0., 0.]),
        ([0., 0., 0.], [0.1, 0.1, 0.], [0., 0., -1.]),
    ] {
        let at = posed(&bones, json!({"hips":hips,"shin":{"reach":to,"pole":pole}})).unwrap();
        assert!(at[2][1].distance(to.into()) < 1e-9, "{to:?}: {}", at[2][1]);
        assert!(at[1][1].distance(at[2][0]) < 1e-9);
        // The knee is on the pole's side of the line from hip to ankle.
        let line = (at[2][1] - at[1][0]).normalize();
        let off = (at[2][0] - at[1][0]) - line * (at[2][0] - at[1][0]).dot(line);
        let pole = DVec3::from(pole) - line * DVec3::from(pole).dot(line);
        assert!(off.normalize().dot(pole.normalize()) > 0.999_999, "{off}");
    }
    // Without a pole it bends as it does at rest, seen from the hips.
    let at = posed(&bones, json!({"hips":[0, 90, 0],"shin":{"reach":[0., 0.4, -0.1]}})).unwrap();
    assert!(at[2][0].x < at[1][0].x - 0.1, "{at:?}");
    // The foot aims from where the shin has put it, and a roll keeps its aim.
    for roll in [0., 90.] {
        let at = posed(&bones, json!({"shin":{"reach":[0.1, 0.3, -0.2]},"foot":{"aim":[0.1, 0.3, -5.],"roll":roll}})).unwrap();
        assert!((at[3][1] - at[3][0]).normalize().distance(DVec3::NEG_Z) < 1e-9, "{at:?}");
    }
    // Looking keeps the head upright.
    let turns = goal::bends(&bones, &serde_json::from_value(json!({"hips":{"look":[2., 1., 0.]}})).unwrap()).unwrap();
    assert!((turns["hips"] * DVec3::NEG_Z).distance(DVec3::X) < 1e-9 && (turns["hips"] * DVec3::Y).distance(DVec3::Y) < 1e-9);
}
#[test]
fn places_out_of_reach_and_missing_poles_are_explained() {
    use serde_json::json;
    let mut bones = leg();
    let fault = |bones: &[Bone], v| posed(bones, v).unwrap_err();
    let e = fault(&bones, json!({"shin":{"reach":[0.1, -0.5, 0.]}}));
    assert_eq!(e.code, "out_of_reach");
    // The place it offers can be reached.
    let offer: [f64; 3] = serde_json::from_str(e.fix.split_once(": ").unwrap().1.split_once(", or").unwrap().0).unwrap();
    posed(&bones, json!({"shin":{"reach":offer}})).unwrap();
    assert_eq!(fault(&bones, json!({"hips":{"reach":[0., 1., 0.]}})).code, "out_of_reach");
    assert_eq!(fault(&bones, json!({"thigh":[9, 0, 0],"shin":{"reach":[0.1, 0.3, 0.]}})).code, "bone_goal");
    assert_eq!(fault(&bones, json!({"foot":{"pole":[1, 0, 0]}})).code, "bone_goal");
    assert_eq!(fault(&bones, json!({"shin":{"reach":[0.1, 0.3, 0.],"pole":[0, 1, 0]}})).code, "no_pole");
    (bones[1].tail.z, bones[2].head.z) = (0., 0.);
    assert_eq!(fault(&bones, json!({"shin":{"reach":[0.1, 0.3, 0.]}})).code, "no_pole");
}
