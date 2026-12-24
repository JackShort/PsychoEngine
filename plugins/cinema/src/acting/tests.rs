use super::*;
use art::visual::{Channel, Clip, Curve, Imported, Key, Local, ModelVertex, Node, Path as Track, Piece};
use glam::{Quat, Vec2};

/// An arm of three joints that swings for two seconds, with one triangle.
fn arm() -> Imported {
    let mut data = Imported::default();
    data.model.source = "arm".into();
    let rig = &mut data.model.rig;
    let mut clip = Clip { name: "wave".into(), length: 2., channels: vec![] };
    for (node, name) in ["shoulder", "elbow", "hand"].into_iter().enumerate() {
        let rest = Local { translation: [0., 0.3, 0.], ..Default::default() };
        rig.nodes.push(Node { name: name.into(), parent: node.checked_sub(1), rest, matrix: None });
        let first = data.stream.keys.len() as u32;
        for k in 0..=60 {
            let time = k as f32 / 30.;
            let value = Quat::from_rotation_z((time * 3. + node as f32).sin() * 0.6).to_array();
            data.stream.keys.push(Key { time, value });
        }
        clip.channels.push(Channel { node, path: Track::Rotation, curve: Curve::Linear, first, count: 61 });
    }
    rig.clips.push(clip);
    for p in [Vec3::ZERO, Vec3::X * 0.1, Vec3::Y * 0.1] {
        data.stream.indices.push(data.stream.vertices.len() as u32);
        data.stream.vertices.push(ModelVertex::new(p, Vec3::Z, Vec2::ZERO));
    }
    let piece = json!({"first":0,"count":3,"node":2,"min":[0,0,0],"max":[0.1,0.1,0]});
    data.model.pieces = vec![serde_json::from_value::<Piece>(piece).unwrap()];
    data
}

/// Where a binding on the hand is at some ticks, in a build of this setting.
fn hand(name: &str, settings: Value) -> (bool, Vec<glam::DVec3>) {
    let mut p = project::template("blank").unwrap();
    let asset = json!({"digest":"","format":"model","source":"fixture","license":"original","settings":settings});
    p.assets.insert("arm".into(), serde_json::from_value(asset).unwrap());
    let hero = json!({"id":"hero","name":"hero","components":{"Visual":{"kind":"model","asset":"arm","clip":"wave"}}});
    p.scene.entities = vec![serde_json::from_value(hero).unwrap()];
    let (mut scene, mut base) = (art::scene::Manifest::default(), art::scene::Geometry::default());
    let models = BTreeMap::from([("arm".into(), arm())]);
    art::visual::compile(&p, &BTreeMap::new(), models, &mut scene.visuals, &mut base.visuals).unwrap();
    let (page, bytes) = base.encode(0, "foundation", 0);
    scene.pages.push(page);

    let folder = std::env::temp_dir().join(format!("pe-acting-{}-{name}", std::process::id()));
    fs::create_dir_all(folder.join("scenery")).unwrap();
    fs::write(folder.join("scenery/foundation.mesh"), bytes).unwrap();
    let meta = folder.join("scenery.json");
    fs::write(&meta, serde_json::to_vec(&scene).unwrap()).unwrap();
    let seq: Sequence = serde_json::from_value(json!({"version":1,"fps":[30,1],"sensorMm":36,
        "shots":[{"id":"a","range":[0,60],"camera":"camera"}],
        "bindings":{"grip":{"entity":"hero","rig":{"node":"hand"},"offset":[0,0.1,0]}}}))
    .unwrap();
    let bank = Catalog::new(&p, &seq, Some(Source { meta: &meta, authored: &p }));
    fs::remove_dir_all(&folder).unwrap();
    let bank = bank.unwrap();
    let still = [Exposure { current: None, previous: None, enabled: true, history: History::default() }];
    let at = |tick| bank.anchor("grip", tick, &still, 1., &seq.shots[0], 0.).unwrap().unwrap().at;
    (!bank.keys.packed.is_empty(), (0..110).step_by(7).map(at).collect())
}

#[test]
fn a_binding_follows_a_packed_clip_like_its_keys() {
    let (packed, a) = hand("packed", json!({}));
    let (exact, b) = hand("exact", json!({"clipPrecision":"exact"}));
    assert!(packed && !exact);
    assert!(a.iter().any(|p| p.distance(a[0]) > 0.1), "{a:?}");
    for (a, b) in a.iter().zip(&b) {
        assert!(a.distance(*b) < 3e-4, "{a} {b}");
    }
}
