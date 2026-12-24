//! Whole recipes, from source to model. Set `MODELER_PICTURES` to a folder to
//! see them.
use super::*;
use crate::kernel::{
    csg,
    preview::{Lens, Shot, sheet},
    recipe,
};
use glam::DVec3;
use serde_json::{Map, Value, json};

fn build(name: &str, source: &str, params: Value, cache: &mut Cache) -> (Model, Stats) {
    let params: Map<String, Value> = params.as_object().cloned().unwrap_or_default();
    let doc = recipe::run(source, &params).unwrap_or_else(|e| panic!("{name}: {e:?}"));
    let (model, stats) = evaluate(&doc, cache).unwrap_or_else(|e| panic!("{name}: {e:?}"));
    for p in &model.parts {
        assert!(p.solid.closure().is_closed() && p.solid.volume() > 0., "{name}: {} is not closed", p.name);
    }
    (model, stats)
}
fn draw(name: &str, model: &Model, poses: &[(&str, f64)]) {
    let Ok(folder) = std::env::var("MODELER_PICTURES") else { return };
    let pose: BTreeMap<String, f64> = poses.iter().map(|(n, v)| ((*n).to_owned(), v.to_radians())).collect();
    let shot = |lens: Lens, pose: &BTreeMap<String, f64>, label: &str| Shot { lens, pose: pose.clone(), label: label.into(), ..Shot::default() };
    let rest = BTreeMap::new();
    let shots = [
        shot(Lens::Hero, &rest, "rest"),
        shot(Lens::Right, &rest, "right"),
        shot(Lens::Hero, &pose, "posed"),
        shot(Lens::Orbit { azimuth: 150., elevation: 30. }, &pose, "posed, behind"),
    ];
    let png = sheet(model, &shots, [640, 480], &[]).unwrap().png().unwrap();
    std::fs::write(format!("{folder}/{name}.png"), png).unwrap();
}
/// Shared volume of two parts in a pose, in cubic centimetres.
fn overlap(m: &Model, a: &str, b: &str, pose: &[(&str, f64)]) -> f64 {
    let world = m.world(&pose.iter().map(|(n, v)| ((*n).to_owned(), v.to_radians())).collect());
    let at = |name: &str| {
        let i = m.find(name).unwrap();
        let mut s = (*m.parts[i].solid).clone();
        s.transform(world[i]);
        s
    };
    csg::overlap(&at(a), &at(b)).unwrap() * 1e6
}

#[test]
fn a_desk_lamp_stays_joined_when_it_bends_and_grows() {
    let source = include_str!("samples/lamp.psy");
    let mut cache = Cache::default();
    let (m, _) = build("lamp", source, json!({}), &mut cache);
    let parents: Vec<_> = m.parts.iter().map(|p| (p.name.as_str(), p.parent)).collect();
    assert_eq!(parents, [("base", None), ("lower", Some(0)), ("upper", Some(1)), ("head", Some(2))]);
    let elbow = |m: &Model| m.parts[2].origin.length();
    assert!((elbow(&m) - 0.3).abs() < 1e-3, "{}", elbow(&m));
    // Longer arms move the joints without touching the base.
    let (long, stats) = build("lamp", source, json!({"reach": 0.5}), &mut cache);
    assert!((elbow(&long) - 0.5).abs() < 1e-3);
    assert_eq!(m.parts[0].digest, long.parts[0].digest);
    assert!(stats.reused > 0);
    assert_eq!(m.clips[0].tracks.len(), 2);
    draw("lamp", &m, &[("lower", -30.), ("upper", 60.), ("head", 20.)]);
}

#[test]
fn a_chest_opens_without_passing_through_itself() {
    let (m, _) = build("chest", include_str!("samples/chest.psy"), json!({}), &mut Cache::default());
    let lid = &m.parts[m.find("lid").unwrap()];
    assert_eq!(lid.parent, Some(0));
    for angle in [0., 5., 45., 105.] {
        let shared = overlap(&m, "chest", "lid", &[("lid", angle)]);
        assert!(shared < 1., "{shared} cm3 at {angle} degrees");
    }
    // The last key opens it: the front edge rises and goes back.
    let end = m.clips[0].tracks[0].keys.last().unwrap();
    let front = end.translation + end.rotation * DVec3::new(0., 0., -0.5);
    assert!(front.y > 0.6 && front.z > 0.3, "{front}");
    draw("chest", &m, &[("lid", 105.)]);
}

#[test]
fn a_cart_has_four_equal_wheels_that_roll() {
    let (m, stats) = build("cart", include_str!("samples/cart.psy"), json!({}), &mut Cache::default());
    draw("cart", &m, &[("wheel_front_right", 30.)]);
    let wheels: Vec<_> = m.parts.iter().filter(|p| p.name.starts_with("wheel_")).collect();
    assert_eq!(wheels.len(), 4);
    assert!(wheels.iter().all(|w| (w.solid.volume() / wheels[0].solid.volume() - 1.).abs() < 1e-6));
    for w in &wheels {
        assert_eq!(overlap(&m, "cart", &w.name, &[]), 0., "{}", w.name);
    }
    assert!(stats.nodes > 20);
    let b = m.bounds().unwrap();
    // All four stand on the ground.
    for w in &wheels {
        let low = w.solid.bounds().unwrap().min.y + w.origin.y;
        assert!((low - b.min.y).abs() < 1e-9);
    }
}

#[test]
fn deformed_shapes_look_smooth_and_carry_what_snaps_to_them() {
    let (m, _) = build("deformed", include_str!("samples/deformed.psy"), json!({}), &mut Cache::default());
    // The knob sits on the end of the bent pipe, half a turn from its foot.
    let knob = &m.parts[m.find("knob").unwrap()];
    let axis = knob.sockets[0].frame.matrix3.y_axis;
    assert!(axis.distance(-DVec3::Y) < 1e-6, "{axis}");
    draw("deformed", &m, &[]);
}
