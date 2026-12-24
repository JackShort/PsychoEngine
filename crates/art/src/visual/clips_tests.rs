use super::*;
use serde_json::json;

struct Dice(u64);
impl Dice {
    /// From -1 to 1.
    fn roll(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / 8_388_608. - 1.
    }
}

/// A body of five limbs with six joints each, a tube of blended vertices
/// around every limb, a rigid hat, a socket, and a face with three shapes.
fn figure() -> Imported {
    let mut data = Imported::default();
    let rig = &mut data.model.rig;
    let node = |name: String, parent, at: Vec3| Node {
        name,
        parent,
        rest: Local { translation: at.to_array(), ..Default::default() },
        matrix: None,
    };
    rig.nodes.push(node("hips".into(), None, vec3(0., 1., 0.)));
    let mut world = vec![vec3(0., 1., 0.)];
    for limb in 0..5 {
        let a = limb as f32 * 1.256;
        let step = vec3(a.sin(), a.cos(), 0.1) * 0.17;
        for k in 0..6 {
            let parent = if k == 0 { 0 } else { rig.nodes.len() - 1 };
            world.push(world[parent] + step);
            rig.nodes.push(node(format!("limb{limb}.{k}"), Some(parent), step));
        }
    }
    let joints = rig.nodes.len();
    rig.nodes.push(node("hat".into(), Some(6), vec3(0., 0.05, 0.)));
    rig.nodes.push(node("socket.hand".into(), Some(12), vec3(0., 0.02, 0.)));
    rig.skins.push(Skin {
        joints: (0..joints).collect(),
        inverse: world.iter().map(|&p| Mat4::from_translation(-p).to_cols_array()).collect(),
    });
    let stream = &mut data.stream;
    for limb in 0..5 {
        for k in 0..6 {
            let own = 1 + limb * 6 + k;
            let before = if k == 0 { 0 } else { own - 1 };
            for side in 0..6 {
                let a = side as f32 * PI / 3.;
                let p = world[own] + vec3(a.cos(), a.sin(), a.sin()) * 0.05;
                let mut v = ModelVertex::new(p, Vec3::Y, Vec2::ZERO);
                v.joints = [own as u16, before as u16, 0, 0];
                v.weights = [160, 95, 0, 0];
                stream.vertices.push(v);
            }
        }
    }
    let body = stream.vertices.len() as u32;
    stream.indices = (0..body).collect();
    for p in [vec3(-0.1, 0., 0.), vec3(0.1, 0., 0.), vec3(0., 0.2, 0.05)] {
        stream.vertices.push(ModelVertex::new(p, Vec3::Y, Vec2::ZERO));
        stream.indices.push(stream.vertices.len() as u32 - 1);
    }
    let piece = |first, count, node, skin| Piece { node, skin, ..Piece::measure_range(first, count) };
    data.model.pieces = vec![piece(0, body, None, Some(0)), piece(body, 3, Some(joints), None)];
    data
}
impl Piece {
    fn measure_range(first: u32, count: u32) -> Self {
        serde_json::from_value(json!({"first":first,"count":count,"min":[-9.,-9.,-9.],"max":[9.,9.,9.]})).unwrap()
    }
}
/// Add a clip that turns every joint, moves the hips and holds the rest.
fn act(data: &mut Imported, name: &str, seconds: f32, rate: f32, noise: f32, seed: u64) {
    let mut dice = Dice(seed * 7919 + 1);
    let steps = (seconds * rate).round() as usize;
    let mut channels = vec![];
    let keys = &mut data.stream.keys;
    let mut track = |node, path, count: usize, value: &mut dyn FnMut(f32) -> [f32; 4]| {
        channels.push(Channel { node, path, curve: Curve::Linear, first: keys.len() as u32, count: count as u32 });
        keys.extend((0..count).map(|k| Key { time: k as f32 / rate, value: value(k as f32 / rate) }));
    };
    for node in 0..31 {
        let wave: [f32; 9] = std::array::from_fn(|_| dice.roll());
        track(node, Path::Rotation, steps + 1, &mut |t| {
            let mut turn = |i: usize| (wave[i] * 7. * t + wave[i + 3] * 3.).sin() * wave[i + 6] * 0.7 + dice.roll() * noise;
            Quat::from_euler(glam::EulerRot::XYZ, turn(0), turn(1), turn(2)).to_array()
        });
        let at = data.model.rig.nodes[node].rest.translation;
        track(node, Path::Translation, if node == 0 { steps + 1 } else { 1 }, &mut |t| {
            [at[0], at[1] + if node == 0 { (t * 5.).sin() * 0.1 } else { 0. }, at[2] + if node == 0 { t * 1.4 } else { 0. }, 0.]
        });
        track(node, Path::Scale, 1, &mut |_| [1., 1., 1., 0.]);
    }
    data.model.rig.clips.push(Clip { name: name.into(), length: steps as f32 / rate, channels });
}
/// The largest distance of any drawn vertex between two versions of a clip.
fn skin_error(a: &Imported, b: &Imported, clip: usize) -> f32 {
    let mut dice = Dice(77);
    let (mut from, mut to) = (Pose::default(), Pose::default());
    let mut worst = 0f32;
    let length = a.model.rig.clips[clip].length;
    for k in 0..700 {
        let t = if k == 0 { length } else { (dice.roll() * 0.5 + 0.5) * length };
        a.model.rig.sample(a.stream.tracks(), Some(clip), t, false, &mut from);
        b.model.rig.sample(b.stream.tracks(), Some(clip), t, false, &mut to);
        for piece in &a.model.pieces {
            for &i in &a.stream.indices[piece.first as usize..][..piece.count as usize] {
                let v = &a.stream.vertices[i as usize];
                let place = |pose: &Pose| {
                    let p = piece.morph.as_ref().map_or(Vec3::from_array(v.pos), |_| {
                        piece.deformed(&a.stream, false, i, pose).0
                    });
                    let Some(skin) = piece.skin.map(|s| &a.model.rig.skins[s]) else {
                        return pose.world[piece.node.unwrap()].transform_point3(p);
                    };
                    v.joints.iter().zip(v.weights).filter(|(_, w)| *w > 0).fold(Vec3::ZERO, |sum, (&j, w)| {
                        let j = j as usize;
                        let m = pose.world[skin.joints[j]] * Mat4::from_cols_array(&skin.inverse[j]);
                        sum + m.transform_point3(p) * (w as f32 / 255.)
                    })
                };
                worst = worst.max(place(&from).distance(place(&to)));
            }
        }
    }
    worst
}
fn copy(data: &Imported) -> Imported {
    let mut bytes = vec![];
    data.stream.write(&mut bytes);
    Imported {
        model: serde_json::from_value(serde_json::to_value(&data.model).unwrap()).unwrap(),
        stream: Stream::read(&bytes).unwrap(),
        detail: Stream::default(),
    }
}
fn exact(names: &[&str]) -> Precision {
    Precision { exact: names.iter().map(|s| s.to_string()).collect(), ..Default::default() }
}

#[test]
fn packed_clips_are_small_and_stay_within_the_limit_at_the_skin() {
    let mut data = figure();
    act(&mut data, "walk", 1.2, 30., 0., 1);
    act(&mut data, "captured", 2.3, 60., 0.002, 2);
    let before = copy(&data);
    let report = data.pack_clips(&Precision::default()).unwrap();
    assert_eq!((report.clips, report.packed_clips), (2, 2));
    // Every joint swings here, all the time. A character with fingers and
    // helper joints at rest shrinks to about a sixth.
    assert!(report.bytes * 7 < report.bytes_before * 2, "{report:?}");
    assert!(report.error > 5e-5 && report.error <= DEFAULT_ERROR, "{report:?}");
    for clip in 0..2 {
        let worst = skin_error(&before, &data, clip);
        // Any time may fall between the ones that the encoder tested.
        assert!(worst > 1e-5 && worst <= DEFAULT_ERROR * 1.03, "{worst}");
    }
    // The stream carries the blocks, and an exact one keeps its old form.
    let mut bytes = vec![];
    data.stream.write(&mut bytes);
    assert_eq!((&bytes[..4], bytes.len()), (&b"VIZ5"[..], data.stream.byte_len()));
    let read = copy(&data);
    assert_eq!(read.stream.packed, data.stream.packed);
    read.model.rig.validate(read.stream.tracks()).unwrap();
    assert!(Stream::read(&bytes[..bytes.len() - 1]).is_err());
    let mut plain = vec![];
    before.stream.write(&mut plain);
    assert_eq!(&plain[..4], b"VIZ3");
}

#[test]
fn a_wider_limit_takes_fewer_bytes_and_is_still_kept() {
    let mut data = figure();
    act(&mut data, "walk", 1.2, 30., 0.001, 3);
    let before = copy(&data);
    let mut last = usize::MAX;
    for error in [2e-5, 1e-4, 1e-3] {
        let mut own = copy(&before);
        let report = own.pack_clips(&Precision { error, exact: vec![] }).unwrap();
        assert!(report.bytes < last);
        last = report.bytes;
        let worst = skin_error(&before, &own, 0);
        assert!(worst <= error * 1.03, "{error} {worst}");
    }
}

#[test]
fn the_result_is_the_same_at_any_number_of_threads() {
    let mut data = figure();
    act(&mut data, "walk", 1.2, 30., 0.001, 4);
    act(&mut data, "run", 0.8, 30., 0., 5);
    let run = |threads| {
        world::parallel::with_threads(threads, || {
            finish(&data, &Precision::default()).clips.into_iter().flatten().map(|c| c.1).collect::<Vec<_>>()
        })
    };
    assert_eq!(run(1), run(8));
}

#[test]
fn authors_can_keep_clips_exact_and_steps_curves_and_sparse_keys_stay() {
    let mut data = figure();
    act(&mut data, "walk", 1.2, 30., 0., 6);
    act(&mut data, "loop", 1.2, 30., 0., 7);
    // Ten seconds with three keys are cheaper than samples.
    let first = data.stream.keys.len() as u32;
    let turn = |x: f32| Quat::from_rotation_x(x).to_array();
    for (time, x) in [(0., 0.), (3.71, 1.), (10., 0.)] {
        data.stream.keys.push(Key { time, value: turn(x) });
    }
    for (time, x) in [(0., 0.), (5., 1.)] {
        data.stream.keys.push(Key { time, value: [x, 0., 0., 0.] });
    }
    for time in [0., 10.] {
        for value in [[0.1, 0., 0., 0.], [time, 1., 0., 0.], [0.; 4]] {
            data.stream.keys.push(Key { time, value });
        }
    }
    let mut channels = vec![Channel { node: 1, path: Path::Rotation, curve: Curve::Linear, first, count: 3 }];
    for (node, curve, first) in [(2, Curve::Step, first + 3), (3, Curve::Cubic, first + 5)] {
        channels.push(Channel { node, path: Path::Translation, curve, first, count: 2 });
    }
    data.model.rig.clips.push(Clip { name: "sparse".into(), length: 10., channels });
    let before = copy(&data);
    let report = data.pack_clips(&exact(&["loop"])).unwrap();
    assert_eq!((report.clips, report.packed_clips), (3, 1));
    data.model.rig.validate(data.stream.tracks()).unwrap();
    let (mut a, mut b) = (Pose::default(), Pose::default());
    for clip in 1..3 {
        for k in 0..50 {
            let t = k as f32 * 0.23;
            before.model.rig.sample(before.stream.tracks(), Some(clip), t, true, &mut a);
            data.model.rig.sample(data.stream.tracks(), Some(clip), t, true, &mut b);
            assert_eq!(a.world, b.world);
        }
    }
    let mut own = copy(&before);
    let off = Precision { error: 0., exact: vec![] };
    assert_eq!(own.pack_clips(&off).unwrap().packed_clips, 0);
    assert_eq!(own.stream.keys.len(), before.stream.keys.len());
    let error = own.pack_clips(&exact(&["lop"])).unwrap_err();
    assert!(error.contains("no clip lop") && error.contains("walk, loop, sparse"), "{error}");
}

#[test]
fn shapes_share_the_limit_with_the_joints() {
    let mut data = figure();
    act(&mut data, "talk", 1.2, 30., 0.0005, 8);
    let vertices = data.model.pieces[0].count;
    let mut span = MorphSpan { vertex: 0, vertices, first: 0, scales: vec![], blocks: vec![], ends: vec![] };
    let mut dice = Dice(9);
    for scale in [0.05, 0.02, 0.01] {
        span.scales.push(scale);
        for _ in 0..vertices {
            let p = vec3(dice.roll(), dice.roll(), dice.roll()) * scale;
            data.stream.deltas.push(MorphDelta::pack(p, Vec3::ZERO, scale));
        }
    }
    data.model.pieces[0].morph = Some(span);
    data.model.pieces[0].node = Some(0);
    let shape = |name: &str| MorphTarget { name: name.into(), weight: 0., wrinkle: [0.; 4] };
    data.model.rig.morphs.insert(0, ["a", "b", "c"].map(shape).to_vec());
    let first = data.stream.keys.len() as u32;
    data.stream.keys.extend((0..37).map(|k| {
        let t = k as f32 / 30.;
        Key { time: t, value: [(t * 4.).sin(), t * 0.8, 0.5 - (t * 9.).cos() * 0.5, 0.] }
    }));
    let talk = Channel { node: 0, path: Path::Weights(0), curve: Curve::Linear, first, count: 37 };
    data.model.rig.clips[0].channels.push(talk);
    let before = copy(&data);
    let report = data.pack_clips(&Precision::default()).unwrap();
    assert_eq!(report.packed_clips, 1);
    assert!(data.stream.keys.is_empty());
    let worst = skin_error(&before, &data, 0);
    assert!(worst <= DEFAULT_ERROR * 1.03, "{worst}");
}

#[test]
fn the_setting_is_read_from_the_model_or_its_recipe() {
    let read = |v| Precision::read(&v);
    assert_eq!(read(json!({})).unwrap(), Precision::default());
    assert_eq!(read(json!({"clipPrecision":"exact"})).unwrap().error, 0.);
    assert_eq!(read(json!({"recipe":{"clipPrecision":0.001}})).unwrap().error, 0.001);
    let own = read(json!({"clipPrecision":{"error":0.0005,"exact":["walk"]}})).unwrap();
    assert_eq!((own.error, own.exact.as_slice()), (0.0005, &["walk".to_string()][..]));
    for bad in [json!("fine"), json!(0), json!(2), json!({"eror":0.1}), json!({"exact":"walk"}), json!([])] {
        assert!(read(json!({"clipPrecision":bad})).is_err(), "{bad}");
    }
}

/// Two models in one export: one packed, one that its author keeps exact.
#[test]
fn an_export_packs_each_model_by_its_own_setting() {
    let (mut a, mut b) = (figure(), figure());
    act(&mut a, "walk", 1.2, 30., 0., 10);
    act(&mut b, "run", 0.8, 30., 0., 11);
    let sources = [("a", copy(&a)), ("b", copy(&b)), ("c", copy(&a))];
    let mut p = world::fixtures::example();
    p.assets.clear();
    for (name, settings) in [("a", json!({})), ("b", json!({"clipPrecision":"exact"})), ("c", json!({"clipPrecision":0.001}))] {
        let asset = json!({"digest":"","format":"model","source":"fixture","license":"original","settings":settings});
        p.assets.insert(name.into(), serde_json::from_value(asset).unwrap());
    }
    let part = |name: &str| json!({"id":name,"name":name,"components":{"Visual":{"kind":"model","asset":name}}});
    p.scene.entities = serde_json::from_value(json!([part("a"), part("b"), part("c")])).unwrap();
    let cook = |p: &world::Project| {
        let models = BTreeMap::from([("a".into(), copy(&a)), ("b".into(), copy(&b)), ("c".into(), copy(&a))]);
        let (mut catalog, mut base) = (Catalog::default(), Stream::default());
        compile(p, &BTreeMap::new(), models, &mut catalog, &mut base).map(|_| (catalog, base))
    };
    let (catalog, base) = cook(&p).unwrap();
    let packed: Vec<bool> = catalog.models.iter().map(|m| m.rig.packed.iter().any(|s| s[1] > 0)).collect();
    assert_eq!(packed, [true, false, true]);
    assert_eq!(base.keys.len(), b.stream.keys.len());
    assert!(catalog.models[2].rig.packed[0][1] < catalog.models[0].rig.packed[0][1]);
    let (mut x, mut y) = (Pose::default(), Pose::default());
    for (model, (_, source)) in catalog.models.iter().zip(&sources) {
        // The identity still names the model file.
        assert_eq!(model.mesh_id, source.mesh_id());
        model.rig.sample(base.tracks(), Some(0), 0.37, false, &mut x);
        source.model.rig.sample(source.stream.tracks(), Some(0), 0.37, false, &mut y);
        assert!(x.world.iter().zip(&y.world).all(|(x, y)| x.abs_diff_eq(*y, 3e-3)));
    }
    p.assets.get_mut("b").unwrap().settings["clipPrecision"] = json!({"exact":["walk"]});
    let error = cook(&p).err().unwrap();
    assert!(error.contains("model b") && error.contains("no clip walk"), "{error}");
}

/// Each clip has its own limit, so a clip with an additive layer on top may be
/// off by the sum of both.
#[test]
fn an_additive_layer_adds_its_own_limit_at_most() {
    let mut data = figure();
    act(&mut data, "walk", 1.2, 30., 0., 12);
    act(&mut data, "sway", 1.2, 30., 0., 13);
    let before = copy(&data);
    data.pack_clips(&Precision::default()).unwrap();
    let mut worst = 0f32;
    for k in 0..200 {
        let layer = json!({"layers":[{"clip":"sway","seconds":k as f32 * 0.0131,"weight":1.,"additive":true}]});
        let animation: world::visual::Animation = serde_json::from_value(layer).unwrap();
        let pose = |d: &Imported| {
            let mut out = Pose::default();
            let play = Playback {
                clip: Some(0),
                seconds: k as f32 * 0.0171,
                speed: 1.,
                looping: true,
                animation: Some(&animation),
                model: Mat4::IDENTITY,
            };
            d.model.rig.controlled(d.stream.tracks(), play, &mut out);
            out
        };
        let (a, b) = (pose(&before), pose(&data));
        let skin = &before.model.rig.skins[0];
        for v in &before.stream.vertices[..180] {
            let place = |p: &Pose| {
                let j = v.joints[0] as usize;
                (p.world[skin.joints[j]] * Mat4::from_cols_array(&skin.inverse[j])).transform_point3(Vec3::from_array(v.pos))
            };
            worst = worst.max(place(&a).distance(place(&b)));
        }
    }
    assert!(worst > DEFAULT_ERROR * 0.5 && worst <= DEFAULT_ERROR * 2., "{worst}");
}
