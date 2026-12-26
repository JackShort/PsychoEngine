use super::*;
use world::visual::evaluator::packed::{Draft, Moving};

// Two unrelated articulated assets, 16 clock groups, 240 independent anchors.
// Each mesh uses several pieces sharing one skeleton, as with clothing.
fn setup() -> (Planner, Manifest) {
    build(false)
}
fn build(packed: bool) -> (Planner, Manifest) {
    let p=project(Value::Array((0..240).map(|id|json!({
        "id":format!("actor{id}"),"name":format!("Actor {id}"),
        "components":{"Driver":{},"Visual":{"kind":"model","asset":if id<200{"blue"}else{"green"},"clip":"move"}}
    })).collect()));
    let mut stream = Stream::default();
    let mut m = Manifest::default();
    for (n, name) in ["blue", "green"].into_iter().enumerate() {
        let mut model = Model {
            source: name.into(),
            ..Default::default()
        };
        let mut clip = Clip {
            name: "move".into(),
            length: 1.,
            channels: vec![],
        };
        for i in 0usize..16 {
            let first = stream.indices.len();
            for point in [Vec3::NEG_X, Vec3::X, Vec3::Y] {
                let mut v = ModelVertex::new(point, Vec3::Z, Vec2::ZERO);
                v.joints[0] = i as u16;
                stream.indices.push(stream.vertices.len() as u32);
                stream.vertices.push(v);
            }
            let mut piece = Piece::measure(&stream, first).unwrap();
            piece.skin = Some(0);
            model.pieces.push(piece);
            model.rig.nodes.push(Node {
                name: format!("joint{i}"),
                parent: i.checked_sub(1),
                ..Default::default()
            });
            clip.channels.push(Channel {
                node: i,
                path: Path::Rotation,
                curve: Curve::Linear,
                first: stream.keys.len() as u32,
                count: 2,
            });
            stream.keys.extend([
                Key {
                    time: 0.,
                    value: Quat::IDENTITY.to_array(),
                },
                Key {
                    time: 1.,
                    value: Quat::from_rotation_y((n + i + 1) as f32 * 0.0625).to_array(),
                },
            ]);
        }
        model.rig.clips.push(clip);
        model.rig.skins.push(Skin {
            joints: (0..16).collect(),
            inverse: vec![Mat4::IDENTITY.to_cols_array(); 16],
        });
        m.visuals.models.push(model);
    }
    m.visuals.slots = (0..240).map(|i| u32::from(i >= 200)).collect();
    if packed {
        let keys = std::mem::take(&mut stream.keys);
        for model in &mut m.visuals.models {
            let mut draft = Draft { steps: 1, ..Default::default() };
            for c in model.rig.clips[0].channels.drain(..) {
                let own = &keys[c.first as usize..][..2];
                draft.moving.push(Moving::new(c.node, c.path, own.iter().map(|k| k.value).collect()));
            }
            draft.sort();
            let block = draft.write(&[20; 16]);
            model.rig.packed.push([stream.packed.len() as u32, block.len() as u32]);
            stream.packed.extend(block);
            model.rig.validate(stream.tracks()).unwrap();
        }
    }
    let mut plan = Planner::new(&p, &m, &mut stream).unwrap();
    plan.shadow_keys = Some(vec![]);
    (plan, m)
}
fn draw(plan: &mut Planner, m: &Manifest, tick: usize) {
    plan.extract(
        &m.visuals,
        &camera(),
        0.,
        tick == 0 || tick == 5,
        false,
        1024,
        None,
        |id| {
            let i = id[5..].parse::<usize>().unwrap();
            let phase = if tick == 1 || tick == 2 { 0 } else { i % 8 };
            Some(Presentation {
                seconds: (phase as f32) * 0.125 + (tick as f32) * 0.03125,
                translation: [(i % 16) as f32, 0., -((i / 16) as f32)],
                rotation: Quat::from_rotation_y(i as f32 * 0.01).to_array(),
                clip: Some("move".into()),
                animation: Some(world::visual::Animation {
                    rate: if i % 2 == 0 { 1. } else { -1. },
                    ..Default::default()
                }),
                visible: !(tick == 2 && i == 7),
                ..Default::default()
            })
        },
    );
}
#[test]
fn shared_rigs_preserve_motion_gi_visibility_and_shadow_history() {
    let (mut shared, m) = setup();
    let (mut direct, _) = setup();
    for model in &mut direct.models {
        model.samples = Default::default()
    }
    for tick in 0..6 {
        draw(&mut direct, &m, tick);
        draw(&mut shared, &m, tick);
        let present = if tick == 2 { 239 } else { 240 };
        let clocks = if tick == 1 || tick == 2 { 2 } else { 16 };
        assert_eq!(shared.stats.sampled, clocks);
        assert_eq!(shared.stats.reused, present - clocks);
        assert_eq!(shared.stats.logical_joints, present * 16);
        // On convergence to a single clock the previous clocks still differ.
        let pairs = match tick {
            2 => 2,
            3 => 17,
            _ => 16,
        };
        assert_eq!(shared.stats.shared_palettes, present - pairs);
        assert_eq!(shared.joints.len(), 16 * pairs);
        assert_eq!(shared.instances.len(), direct.instances.len());
        assert_eq!(shared.stats.culled, direct.stats.culled);
        assert_eq!(shared.stats.triangles, direct.stats.triangles);
        assert_eq!(
            bytemuck::cast_slice::<_, u8>(&shared.proxies),
            bytemuck::cast_slice::<_, u8>(&direct.proxies)
        );
        for (a, b) in shared.instances.iter().zip(&direct.instances) {
            let (ia, ib) = (((a.meta[1] & JOINT_MASK) - 1) as usize, ((b.meta[1] & JOINT_MASK) - 1) as usize);
            let mut normalized = *a;
            normalized.meta[1] = (a.meta[1] & !JOINT_MASK) | (b.meta[1] & JOINT_MASK);
            assert_eq!(bytemuck::bytes_of(&normalized), bytemuck::bytes_of(b));
            assert_eq!(
                bytemuck::cast_slice::<_, u8>(&shared.joints[ia..ia + 16]),
                bytemuck::cast_slice::<_, u8>(&direct.joints[ib..ib + 16])
            );
        }
        let stamps = |p: &Planner| {
            p.shadow_keys
                .as_ref()
                .unwrap()
                .iter()
                .map(|v| v.stamp)
                .collect::<Vec<_>>()
        };
        assert_eq!(stamps(&shared), stamps(&direct));
    }
}

#[test]
fn packed_clips_draw_what_their_keys_draw() {
    let (mut packed, m) = build(true);
    let (mut exact, keyed) = setup();
    for tick in 0..6 {
        draw(&mut packed, &m, tick);
        draw(&mut exact, &keyed, tick);
        assert_eq!(packed.stats.sampled, exact.stats.sampled);
        assert_eq!(packed.joints.len(), exact.joints.len());
        assert!(!packed.joints.is_empty());
        let floats = |p: &Planner| bytemuck::cast_slice::<_, f32>(&p.joints).to_vec();
        for (a, b) in floats(&packed).into_iter().zip(floats(&exact)) {
            // Up to 57 degrees in one step, down a chain of 16 joints. The
            // encoder keeps samples much closer.
            assert!((a - b).abs() < 5e-4, "{a} {b}");
        }
    }
}

#[test]
fn cloth_hangs_still_on_what_is_a_few_pixels_across() {
    assert!(drapes(32., false) && !drapes(31., false));
    // On the edge it does not switch back and forth.
    assert!(drapes(25., true) && !drapes(23., true));
}
