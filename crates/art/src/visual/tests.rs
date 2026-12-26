use super::*;
use cook::FIRST_DETAIL;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::Visual;

fn visual(v: Value) -> Visual {
    serde_json::from_value(v).unwrap()
}

#[test]
fn visual_page_counts_are_independent_of_authoring_presets() {
    let vertices = scene::MAX_CONFIGURED_VERTICES + 1;
    let indices = scene::MAX_CONFIGURED_INDICES + 3;
    assert!(addressable_geometry(vertices, indices));
    assert!(!addressable_geometry(ADDRESS_LIMIT + 1, 3));
    assert!(!addressable_geometry(3, ADDRESS_LIMIT + 1));

    // The header alone cannot authorize an allocation. The input must
    // actually contain every declared byte, also for large legacy pages.
    for magic in [MAGIC, MORPH_MAGIC, LEGACY_MAGIC, LEGACY_MORPH_MAGIC] {
        let header = [magic, vertices as u32, indices as u32, 0];
        let error = Stream::read(bytemuck::cast_slice(&header)).unwrap_err();
        assert_eq!(error, "truncated model stream");
        let bad = [magic, 3, u32::MAX, 0];
        let error = Stream::read(bytemuck::cast_slice(&bad)).unwrap_err();
        assert_eq!(error, "invalid visual stream header");
    }

    let stream = Stream {
        vertices: vec![ModelVertex::zeroed()],
        indices: vec![0, 0, 1],
        ..Default::default()
    };
    let error = stream.validate().unwrap_err();
    assert!(error.contains("1 vertices, 3 indices"), "{error}");
}

#[test]
fn a_shape_of_many_groups_stays_closed() {
    let mut p = world::fixtures::example();
    p.scene.entities.truncate(1);
    p.scene.entities[0].components.visual = Some(visual(json!({"kind": "sphere", "segments": 96, "size": [2, 2, 2]})));
    let (mut catalog, mut stream) = (Catalog::default(), Stream::default());
    compile(&p, &BTreeMap::new(), BTreeMap::new(), &mut catalog, &mut stream).unwrap();
    let words = pack::vertices(&stream.vertices);
    let mut card = vec![];
    pack::heads(&words).for_each(|h| h.unpack(&mut card));
    let card: Vec<_> = card.iter().map(|v| v.pos.map(|v| (v + 0.).to_bits())).collect();
    assert!(pack::heads(&words).count() > 1);
    let mut edges = BTreeMap::<_, i32>::new();
    for t in stream.indices.chunks_exact(3) {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            let (a, b) = (card[a as usize], card[b as usize]);
            *edges.entry((a.min(b), a.max(b))).or_default() += i32::from(a < b) - i32::from(b < a);
        }
    }
    assert_eq!(edges.values().filter(|n| **n != 0).count(), 0, "of {} edges", edges.len());
}

#[test]
fn morph_pose_layer_masks_crossfades_overrides_and_reverse_seeks() {
    let mut rig = Rig::default();
    rig.nodes = vec![
        Node {
            name: "head".into(),
            ..Default::default()
        },
        Node {
            name: "face".into(),
            parent: Some(0),
            matrix: Some(Mat4::IDENTITY.to_cols_array()),
            ..Default::default()
        },
    ];
    rig.morphs.insert(
        1,
        vec![MorphTarget {
            name: "smile".into(),
            weight: 0.25,
            wrinkle: [0.; 4],
        }],
    );
    let keys = [
        Key {
            time: 0.,
            value: [0.; 4],
        },
        Key {
            time: 1.,
            value: [1., 0., 0., 0.],
        },
    ];
    rig.clips.push(Clip {
        name: "greet".into(),
        length: 1.,
        channels: vec![Channel {
            node: 1,
            path: Path::Weights(0),
            curve: Curve::Linear,
            first: 0,
            count: 2,
        }],
    });
    rig.validate(&keys).unwrap();
    let mut pose = Pose::default();
    let anim=serde_json::from_value(json!({
        "transition":{"clip":null,"seconds":0.,"rate":1.,"elapsed":0.5,"duration":1.},
        "layers":[{"clip":"greet","mask":"head","seconds":0.75,"weight":0.5,"additive":true}],
        "morphs":[{"node":"face","target":"#0","weight":-0.5,"mix":0.5},{"node":"#1","target":"blink","weight":1.}]
    })).unwrap();
    // Reverse .25 -> .75. Transition .25 -> .75 at half time yields .5.
    // Add half the layer delta (.25), then mix equally with -.5.
    for _ in 0..3 {
        let stats = rig.controlled(
            &keys,
            Playback {
                clip: Some(0),
                seconds: 0.25,
                speed: -1.,
                looping: false,
                animation: Some(&anim),
                model: Mat4::IDENTITY,
            },
            &mut pose,
        );
        assert_eq!(pose.weights(Some(1)), &[0.125]);
        assert_eq!(
            (stats.morphs, stats.layers, stats.fades, stats.unresolved),
            (1, 1, 1, 1)
        );
        rig.sample(&keys, Some(0), -3.25, true, &mut pose);
        assert_eq!(pose.weights(Some(1)), &[0.75]);
        rig.sample(&keys, None, 0., true, &mut pose);
        assert_eq!(pose.weights(Some(1)), &[0.25]);
    }
    let mut changed: Rig = serde_json::from_value(serde_json::to_value(&rig).unwrap()).unwrap();
    rig.compatible_rest(&changed).unwrap();
    changed.morphs.get_mut(&1).unwrap()[0].name = "sad".into();
    assert!(rig.compatible_rest(&changed).is_err());
}

#[test]
fn morph_shape_packet_is_optional_validated_and_quantized() {
    let mut g = shape::build(&visual(json!({"kind":"plane"})))
        .unwrap()
        .stream;
    let mut bytes = Vec::new();
    g.write(&mut bytes);
    assert_eq!(&bytes[..4], b"VIZ3");
    assert!(Stream::read(&bytes).unwrap().deltas.is_empty());
    let displacement = vec3(-2.3, 0.01, 0.7);
    let normal = vec3(0.38, -1.6, 0.);
    let delta = MorphDelta::pack(displacement, normal, 2.3);
    assert_eq!(std::mem::size_of::<MorphDelta>(), 12);
    assert!(delta.displacement(2.3).abs_diff_eq(displacement, 0.00004));
    assert!(delta.direction().abs_diff_eq(normal, 0.00004));
    let old = bytes.len();
    g.deltas = vec![delta; g.vertices.len()];
    bytes.clear();
    g.write(&mut bytes);
    assert_eq!(&bytes[..4], b"VIZ4");
    assert_eq!(bytes.len(), g.byte_len());
    assert_eq!(Stream::read(&bytes).unwrap().deltas, g.deltas);
    assert!(Stream::read(&bytes[..bytes.len() - 1]).is_err());
    bytes[old..old + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(Stream::read(&bytes).is_err());
}

#[test]
fn primitive_winding_uv_and_normal_agree() {
    for shape in [
        "box", "sphere", "capsule", "cylinder", "cone", "tube", "torus", "plane",
    ] {
        for segments in [3, 24, 31, 128] {
            let v =
                visual(json!({"kind":shape,"size":[1.0,2.8,1.2],"segments":segments,"bevel":0.12}));
            let mesh = shape::build(&v).unwrap();
            let g = &mesh.stream;
            g.validate().unwrap();
            assert!(
                g.vertices
                    .iter()
                    .all(|v| v.uv.iter().all(|u| u.abs() <= 1.0001))
            );
            for tri in g.indices.chunks_exact(3) {
                let vs = [tri[0], tri[1], tri[2]].map(|i| g.vertices[i as usize]);
                let [a, b, c] = vs.map(|v| Vec3::from_array(v.pos));
                let normal = (b - a).cross(c - a);
                assert!(
                    normal.length() > 1e-10,
                    "zero-area {shape} {segments} {tri:?}"
                );
                let smooth = vs
                    .into_iter()
                    .map(|v| vec3(v.normal[0] as f32, v.normal[1] as f32, v.normal[2] as f32))
                    .sum::<Vec3>();
                assert!(
                    normal.dot(smooth) > 0.,
                    "inverted {shape} {segments} {tri:?}"
                );
            }
        }
    }
}
#[test]
fn explicit_and_generated_normals_and_uv_repeats() {
    let mut v = visual(
        json!({"kind":"mesh","positions":[[0,0,0],[1,0,0],[0,1,0],[1,1,0]],"indices":[0,1,2,2,1,3],
        "uv":[[-1,0],[3,0],[-1,3],[3,3]]}),
    );
    let mesh = shape::build(&v).unwrap();
    assert!(
        mesh.stream
            .vertices
            .iter()
            .all(|v| v.normal == [0, 0, 127, 0])
    );
    assert_eq!(mesh.stream.vertices[0].uv, [-1., 0.]);
    v.indices.clear();
    v.positions.pop();
    v.uv.pop();
    v.normals = vec![[0., 0., -2.]; 3];
    let mesh = shape::build(&v).unwrap();
    assert_eq!(mesh.stream.indices, [0, 1, 2]);
    assert!(
        mesh.stream
            .vertices
            .iter()
            .all(|v| v.normal == [0, 0, -127, 0])
    );
}

#[test]
fn duplicate_models_keep_one_geometry_and_stable_preorder_slots() {
    let mut p = world::fixtures::example();
    p.scene.entities=serde_json::from_value(json!([
        {"id":"test","name":"A","components":{"Visual":{"parts":[{"kind":"sphere"},{"kind":"box","parts":[{"kind":"sphere","size":[2,3,4],"color":"#ff0000"}]}]}}},
        {"id":"other","name":"B","components":{"Visual":{"kind":"sphere","segments":12}}}
    ])).unwrap();
    let mut catalog = Catalog::default();
    let mut g = Stream::default();
    let pages = compile(&p, &BTreeMap::new(), BTreeMap::new(), &mut catalog, &mut g).unwrap();
    assert_eq!(catalog.models.len(), 3);
    assert_eq!(catalog.slots, [0, 1, 0, 2]);
    assert!(pages.is_empty());
    catalog.validate(&g).unwrap();

    // What only cells place gets a page of its own, once it is worth a request.
    // A model that the scene shows as well stays in the foundation.
    let mut q = p.clone();
    q.scene.entities.extend(serde_json::from_value::<Vec<world::Entity>>(json!([
        {"id":"again","name":"C","components":{"Visual":{"kind":"sphere"}}},
        {"id":"near","name":"D","components":{"Visual":{"parts":[{"kind":"sphere","segments":48},{"kind":"box","size":[1,2,1]}]}}}
    ])).unwrap());
    let (mut paged, mut foundation) = (Catalog::default(), Stream::default());
    let (mut pages, _) = compile_lit(&q, &BTreeMap::new(), BTreeMap::new(), &mut paged, &mut foundation, p.scene.entities.len(), &crate::work::Bare, None).unwrap();
    let own = paged.models.iter().filter_map(|m| m.page).collect::<Vec<_>>();
    assert_eq!((own.as_slice(), pages.keys().copied().collect::<Vec<_>>()), (&[FIRST_DETAIL][..], vec![FIRST_DETAIL]));
    let slot = paged.models.iter().position(|m| m.page.is_some()).unwrap();
    assert_eq!(paged.slots, [0, 1, 0, 2, 0, slot as u32, 1]);
    paged.validate(&foundation).unwrap();
    let page = pages.get_mut(&FIRST_DETAIL).unwrap();
    paged.models[slot].validate_page(page, false).unwrap();
    // The page holds what the foundation of a scene without cells would.
    let (mut whole, mut all) = (Catalog::default(), Stream::default());
    assert!(compile(&q, &BTreeMap::new(), BTreeMap::new(), &mut whole, &mut all).unwrap().is_empty());
    let piece = &whole.models[slot].pieces[0];
    let shared = &all.indices[piece.first as usize..][..page.indices.len()];
    assert!(page.indices.iter().map(|i| i + whole.models[slot].vertex_base).eq(shared.iter().copied()));
    assert_eq!(all.vertices.len(), foundation.vertices.len() + page.vertices.len());
    page.indices.pop();
    assert!(paged.models[slot].validate_page(page, false).is_err());

    // Glass on such a page has the triangles of each of its bodies in one run.
    let mut windows = Stream::default();
    for k in 0..15 {
        let v = shape::build(&visual(json!({"kind":"box"}))).unwrap().stream;
        let first = windows.vertices.len() as u32;
        windows.vertices.extend(v.vertices.iter().map(|p| ModelVertex { pos: [p.pos[0] + 3. * k as f32, p.pos[1], p.pos[2]], ..*p }));
        windows.indices.extend(v.indices.iter().map(|i| first + i));
    }
    let count = windows.indices.len() / 15;
    let (all, triangles) = (windows.indices.clone(), count / 3);
    windows.indices = (0..triangles).flat_map(|t| (0..15).map(move |k| k * triangles + t)).flat_map(|t| all[t * 3..][..3].to_vec()).collect();
    let mut piece = Piece::measure(&windows, 0).unwrap();
    piece.material.shading = Some(serde_json::from_value(json!({"family":"glass"})).unwrap());
    let model = Model { source: "windows".into(), pieces: vec![piece], ..Default::default() };
    let windows = Imported { model, stream: windows, ..Default::default() };
    assert_eq!(bodies::split(&windows.stream.vertices, &windows.stream.indices).unwrap().1.len(), all.len());
    let mut q = p.clone();
    let asset = json!({"format":"model","digest":"abc","source":"windows.glb","license":"fixture"});
    q.assets.insert("windows".into(), serde_json::from_value(asset).unwrap());
    let house = json!({"id":"house","name":"H","components":{"Visual":{"kind":"model","asset":"windows"}}});
    q.scene.entities.push(serde_json::from_value(house).unwrap());
    let models = BTreeMap::from([("windows".to_string(), windows)]);
    let (pages, _) = compile_lit(&q, &BTreeMap::new(), models, &mut Catalog::default(), &mut Stream::default(), p.scene.entities.len(), &crate::work::Bare, None).unwrap();
    let page = &pages[&FIRST_DETAIL];
    let (found, order) = bodies::split(&page.vertices, &page.indices).unwrap();
    assert!(order.is_empty() && found.iter().map(|b| (b.first as usize, b.count as usize)).eq((0..15).map(|k| (k * count, count))), "{found:?}");

    // Trailing slots become models that streamed cells share. Copies count
    // against the same limits, and posed ones give way until they fit.
    let mut streamed = Catalog { slots: catalog.slots.clone(), ..Default::default() };
    streamed.models = (0..3).map(|_| Model { pieces: vec![Piece::default()], ..Default::default() }).collect();
    streamed.models[2].rig.nodes = (0..3).map(|_| Node::default()).collect();
    let places = BTreeMap::from([("still".to_string(), 1_000_000), ("posed".to_string(), 1_000_000)]);
    streamed.bind_cells(&["still".into(), "posed".into()], &places).unwrap();
    assert_eq!(streamed.slots, [0, 1]);
    assert_eq!(streamed.cells["still"], CellModel { slot: 0, places: 1_000_000 });
    let posed = streamed.cells["posed"];
    assert!(posed.slot == 2 && posed.places > 1 && 3 * posed.places as usize <= MAX_PALETTE, "{posed:?}");
    assert_eq!(streamed.copies().unwrap(), [[1, 1_000_000], [1, 0], [0, u64::from(posed.places)]]);
    assert_eq!(streamed.placement_counts().unwrap().0, 1_000_002 + posed.places as usize);

    catalog.models[1].pieces[0].first = 0;
    assert!(catalog.validate(&g).is_err());
}

#[test]
fn packets_are_bounded_and_require_exact_index_and_joint_coverage() {
    let mut asset = shape::build(&visual(json!({"kind":"plane"}))).unwrap();
    let g = &mut asset.stream;
    let mut bytes = vec![];
    g.write(&mut bytes);
    assert_eq!(std::mem::size_of::<ModelVertex>(), 44);
    assert_eq!(g.byte_len(), bytes.len());
    // A stream written before tangents reads with none, the rest unchanged.
    let mut legacy = bytes[..16].to_vec();
    legacy[..4].copy_from_slice(b"VIZ1");
    for v in &g.vertices {
        legacy.extend_from_slice(&bytemuck::bytes_of(v)[..40]);
    }
    legacy.extend_from_slice(&bytes[16 + 44 * g.vertices.len()..]);
    let old = Stream::read(&legacy).unwrap();
    assert!(old.vertices.iter().zip(&g.vertices).all(|(a, b)| a.tangent == [0; 4] && a.pos == b.pos && a.weights == b.weights && a.uv == b.uv));
    assert_eq!(Stream::read(&bytes).unwrap().indices, g.indices);
    assert!(Stream::read(&bytes[..bytes.len() - 1]).is_err());
    bytes.extend([0]);
    assert!(Stream::read(&bytes).is_err());
    bytes[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(Stream::read(&bytes).is_err());
    g.vertices[0].weights = [200, 20, 0, 0];
    assert!(g.validate().is_err());
    g.vertices[0].weights = [255, 0, 0, 0];
    let m = &mut asset.model;
    m.detail = Some(Detail {
        page: 32,
        threshold: 100.,
        ranges: vec![[0, 6]],
    });
    m.validate_detail(g).unwrap();
    m.detail.as_mut().unwrap().ranges[0] = [1, 3];
    assert!(m.validate_detail(g).is_err());
    m.detail.as_mut().unwrap().ranges[0] = [0, 6];
    m.rig.nodes.push(Node::default());
    m.rig.skins.push(Skin {
        joints: vec![0],
        inverse: vec![Mat4::IDENTITY.to_cols_array()],
    });
    m.pieces[0].skin = Some(0);
    m.validate(g).unwrap();
    g.vertices[0].joints[0] = 1;
    assert!(m.validate(g).is_err());
    assert!(m.validate_detail(g).is_err());
}

#[test]
fn sampled_pose_supports_hierarchy_slerp_step_cubic_loop_and_seek() {
    let mut rig = Rig::default();
    let mut keys = vec![];
    rig.nodes.push(Node::default());
    rig.nodes.push(Node {
        parent: Some(0),
        rest: Local {
            translation: [1., 0., 0.],
            ..Default::default()
        },
        ..Default::default()
    });
    rig.skins.push(Skin {
        joints: vec![1],
        inverse: vec![Mat4::from_translation(Vec3::NEG_X).to_cols_array()],
    });
    let mut clip = Clip {
        name: "move".into(),
        length: 2.,
        channels: vec![],
    };
    let mut add = |node, path, curve, values: Vec<Vec4>| {
        let stride = if curve == Curve::Cubic { 3 } else { 1 };
        clip.channels.push(Channel {
            node,
            path,
            curve,
            first: keys.len() as u32,
            count: (values.len() / stride) as u32,
        });
        keys.extend(values.into_iter().enumerate().map(|(i, v)| Key {
            time: (i / stride) as f32 * 2.,
            value: v.to_array(),
        }));
    };
    add(
        0,
        Path::Translation,
        Curve::Cubic,
        vec![
            Vec4::ZERO,
            Vec4::ZERO,
            Vec4::X * 2.,
            Vec4::ZERO,
            Vec4::X * 2.,
            Vec4::ZERO,
        ],
    );
    add(
        0,
        Path::Rotation,
        Curve::Linear,
        vec![
            Vec4::W,
            Vec4::from_array(Quat::from_rotation_y(FRAC_PI_2).to_array()),
        ],
    );
    add(
        1,
        Path::Scale,
        Curve::Step,
        vec![Vec3::ONE.extend(0.), Vec3::splat(2.).extend(0.)],
    );
    rig.clips.push(clip);
    rig.validate(&keys).unwrap();
    let mut pose = Pose::default();
    rig.sample(&keys, None, 1., true, &mut pose);
    assert!(pose.joints[0].abs_diff_eq(Mat4::IDENTITY, 1e-5));
    for time in [1., 19., -1.] {
        rig.sample(&keys, Some(0), time, true, &mut pose);
        assert!(
            pose.joints[0]
                .transform_point3(Vec3::ZERO)
                .abs_diff_eq(Vec3::X * 1.5, 1e-5)
        );
        let expected = Quat::from_rotation_y(FRAC_PI_2 * 0.5) * Vec3::X;
        assert!(
            pose.joints[0]
                .transform_vector3(Vec3::X)
                .abs_diff_eq(expected, 1e-5)
        );
    }
    rig.sample(&keys, Some(0), 3., false, &mut pose);
    assert!(
        pose.joints[0]
            .transform_vector3(Vec3::X)
            .abs_diff_eq(Vec3::NEG_Z * 2., 1e-5)
    );
    keys[2].time = 0.1;
    assert!(rig.validate(&keys).is_err());
    keys[2].time = 0.;
    rig.nodes[0].parent = Some(1);
    assert!(rig.validate(&keys).is_err());
}

#[test]
fn indirect_light_can_cross_openings() {
    let v = visual(json!({"kind":"mesh",
        "positions":[[0,0,0],[1,0,0],[1,6,0],[0,6,0],[5,0,0],[6,0,0],[6,6,0],[5,6,0],[1,5,0],[5,5,0]],
        "indices":[0,1,2,0,2,3,4,5,6,4,6,7,8,9,7,8,7,2]}));
    let arch = shape::build(&v).unwrap();
    let piece = &arch.model.pieces[0];
    let (boxes, _) = proxy::build(piece, &arch.stream, [piece.first, piece.count]);
    assert!(boxes.len() >= 3 && boxes.len() <= 24);
    let blocked = |x: f32, y: f32| {
        boxes
            .iter()
            .any(|[lo, hi]| lo[0] <= x && x <= hi[0] && lo[1] <= y && y <= hi[1])
    };
    assert!(blocked(0.5, 2.) && blocked(5.5, 2.) && blocked(3., 5.5));
    assert!(!blocked(3., 2.));
}

fn armature() -> Rig {
    let mut rig = Rig::default();
    for (name, parent, translation) in [
        ("root", None, Vec3::ZERO),
        ("shoulder", Some(0), Vec3::ZERO),
        ("elbow", Some(1), Vec3::X),
        ("hand", Some(2), Vec3::X),
        ("head", Some(0), Vec3::Y * 2.),
    ] {
        rig.nodes.push(Node {
            name: name.into(),
            parent,
            rest: Local {
                translation: translation.to_array(),
                ..Default::default()
            },
            matrix: None,
        });
    }
    rig
}

#[test]
fn analytic_ik_and_look_limit_use_world_targets_without_changing_bone_lengths() {
    let rig = armature();
    let model = trs(vec3(2., 1., -2.), vec3(0., 0.4, 0.), vec3(1.2, 2., 0.8));
    let point = |p: Vec3| model.transform_point3(p).to_array();
    let mut controls = world::visual::Animation::default();
    controls.ik.push(world::visual::Ik {
        root: "shoulder".into(),
        joint: "elbow".into(),
        end: "hand".into(),
        target: point(vec3(1., 1., 0.)),
        pole: Some(point(Vec3::Y * 2.)),
        ..Default::default()
    });
    controls.look.push(world::visual::Look {
        node: "head".into(),
        limit: PI / 4.,
        target: point(vec3(3., 2., 0.)),
        ..Default::default()
    });
    let mut pose = Pose::default();
    let sample = |animation: &world::visual::Animation, out: &mut Pose| {
        rig.controlled(
            &[],
            Playback {
                clip: None,
                seconds: 0.,
                speed: 1.,
                looping: true,
                model,
                animation: Some(animation),
            },
            out,
        )
    };
    let stats = sample(&controls, &mut pose);
    assert_eq!((stats.ik, stats.look, stats.unresolved), (1, 1, 0));
    assert!(pose.world[2].w_axis.truncate().abs_diff_eq(Vec3::Y, 1e-4));
    assert!(
        pose.world[3]
            .w_axis
            .truncate()
            .abs_diff_eq(vec3(1., 1., 0.), 1e-4)
    );
    let forward = pose.world[4].transform_vector3(Vec3::Z);
    assert!(forward.abs_diff_eq(vec3(1., 0., 1.).normalize(), 1e-4));
    controls.ik[0].target = point(vec3(10., 0., 0.));
    sample(&controls, &mut pose);
    assert!(
        pose.world[3]
            .w_axis
            .truncate()
            .abs_diff_eq(vec3(2., 0., 0.), 1e-4)
    );
    controls.ik[0].joint = "missing".into();
    controls.look[0].node = "#4".into();
    let stats = sample(&controls, &mut pose);
    assert_eq!((stats.ik, stats.look, stats.unresolved), (0, 1, 1));
    assert!(
        pose.world[3]
            .w_axis
            .truncate()
            .abs_diff_eq(vec3(2., 0., 0.), 1e-4)
    );
}

#[test]
fn crossfade_layers_and_subtree_mask_are_seek_independent() {
    let mut rig = armature();
    let channel = |node, first| Channel {
        node,
        path: Path::Translation,
        curve: Curve::Linear,
        first,
        count: 1,
    };
    rig.clips = vec![
        Clip {
            name: "a".into(),
            length: 1.,
            channels: vec![channel(0, 0)],
        },
        Clip {
            name: "b".into(),
            length: 1.,
            channels: vec![channel(0, 1)],
        },
        Clip {
            name: "overlay".into(),
            length: 1.,
            channels: vec![channel(0, 2), channel(2, 3)],
        },
    ];
    let keys = [0., 2., 10., 3.].map(|x| Key {
        time: 0.,
        value: [x, 0., 0., 0.],
    });
    rig.validate(&keys).unwrap();
    let layer = world::visual::Layer {
        clip: "overlay".into(),
        weight: 0.5,
        additive: true,
        mask: Some("shoulder".into()),
        ..Default::default()
    };
    let a = world::visual::Animation {
        transition: Some(world::visual::Transition {
            clip: Some("a".into()),
            seconds: 0.,
            rate: 1.,
            elapsed: 0.5,
            duration: 1.,
        }),
        layers: vec![layer],
        ..Default::default()
    };
    let mut pose = Pose::default();
    for t in [0., 0.86, 0.33, 0.] {
        let stats = rig.controlled(
            &keys,
            Playback {
                clip: Some(1),
                seconds: t,
                speed: 1.,
                looping: true,
                model: Mat4::IDENTITY,
                animation: Some(&a),
            },
            &mut pose,
        );
        assert_eq!((stats.fades, stats.layers, stats.missing_clips), (1, 1, 0));
        assert_eq!(pose.world[0].w_axis.x, 1.);
        assert_eq!(pose.world[2].w_axis.x, 3.);
        assert_eq!(pose.world[3].w_axis.x, 4.);
    }
    assert_eq!(rig.clock(Some(0), 0.25, -1., false), 0.75);
}
#[test]
fn metre_tiles_keep_their_scale_on_separate_faces_and_caps() {
    let make = |kind: &str, size: [f32; 3]| {
        visual(json!({"kind":kind,"size":size,"uvMeters":[2.0,0.5],"segments":24}))
    };
    let a = make("box", [8., 1., 2.]);
    let b = make("box", [6., 1., 2.]);
    assert_ne!(a.geometry_key(), b.geometry_key());
    let g = shape::build(&a).unwrap().stream;
    let span = |vertices: &[ModelVertex]| {
        vertices
            .iter()
            .map(|v| Vec2::from_array(v.uv))
            .fold(Vec2::ZERO, Vec2::max)
    };
    assert_eq!(span(&g.vertices[..8]), vec2(4., 2.));
    assert_eq!(span(&g.vertices[8..16]), vec2(1., 16.));
    assert_eq!(span(&g.vertices[16..]), vec2(0.5, 4.));
    let plane = shape::build(&make("plane", [8., 1., 2.])).unwrap();
    assert_eq!(span(&plane.stream.vertices), vec2(4., 4.));
    let column = shape::build(&make("cylinder", [2., 5., 2.])).unwrap();
    assert_eq!(span(&column.stream.vertices[..96]), vec2(1., 4.));
    let side = span(&column.stream.vertices[96..]);
    assert_eq!(side.y, 10.);
    assert!((side.x - std::f32::consts::PI).abs() < 0.01);
}

#[test]
fn repeated_material_sections_are_distinct_from_model_and_rig_limits() {
    let asset = shape::build(&visual(json!({"kind":"plane"}))).unwrap();
    let mut model = asset.model;
    let mut second: Piece = serde_json::from_value(serde_json::to_value(&model.pieces[0]).unwrap()).unwrap();
    model.pieces[0].count = 3;
    second.first = 3;
    second.count = 3;
    model.pieces.push(second);
    let copies = MAX_PARTS / 2 + 1;
    let mut catalog = Catalog {
        models: vec![model],
        slots: vec![0; copies],
        ..Default::default()
    };
    assert_eq!(catalog.placement_counts(), Ok((copies * 2, 0)));
    catalog.validate(&asset.stream).unwrap();

    catalog.slots[0] = 1;
    assert!(catalog.placement_counts().is_err());
    catalog.slots[0] = 0;
    catalog.slots.resize(MAX_PARTS + 1, 0);
    assert!(catalog.validate(&asset.stream).is_err());
    catalog.slots.truncate(copies);
    // 4 nodes * 32,769 copies = 131,076 nodes succeeds under the lifted MAX_PALETTE (1,048,575).
    catalog.models[0].rig.nodes.resize_with(4, Node::default);
    catalog.validate(&asset.stream).unwrap();
    // Exceeding MAX_PALETTE (1,048,575) still fails with a clear node budget error.
    let overflow_nodes = MAX_PALETTE / copies + 1;
    let expected_total = copies * overflow_nodes;
    catalog.models[0].rig.nodes.resize_with(overflow_nodes, Node::default);
    let problem = catalog.validate(&asset.stream).unwrap_err();
    assert!(problem.contains(&format!("{expected_total} nodes")), "{problem}");
}

#[test]
fn native_target_lifts_part_and_morph_validation_limits() {
    let asset = shape::build(&visual(json!({"kind":"plane"}))).unwrap();
    let mut catalog = Catalog {
        models: vec![asset.model],
        slots: vec![0; MAX_PARTS + 1],
        ..Default::default()
    };
    assert!(catalog.placement_counts_for(false).is_err());
    assert!(catalog.validate_for(&asset.stream, false).is_err());
    assert_eq!(catalog.placement_counts_for(true), Ok((MAX_PARTS + 1, 0)));
    catalog.validate_for(&asset.stream, true).unwrap();

    // Native limit still bounds runaway allocations.
    catalog.slots.resize(NATIVE_MAX_PARTS + 1, 0);
    assert!(catalog.placement_counts_for(true).is_err());

    // Native morph streams accept > MAX_MORPH_DELTAS records (up to NATIVE_MAX_MORPH_DELTAS).
    let mut morph_stream = asset.stream;
    morph_stream.deltas = vec![MorphDelta::default(); MAX_MORPH_DELTAS + 1];
    assert!(morph_stream.validate_for(false).is_err());
    morph_stream.validate_for(true).unwrap();
    let mut encoded = Vec::new();
    morph_stream.write(&mut encoded);
    assert!(Stream::read_for(&encoded, false).is_err());
    let decoded = Stream::read_for(&encoded, true).unwrap();
    assert_eq!(decoded.deltas.len(), MAX_MORPH_DELTAS + 1);

    // bind_cells / bind_cells_for(true) accept > MAX_PARTS (65_536) slots up to NATIVE_MAX_PARTS,
    // while portable bind_cells_for(false) enforces MAX_PARTS.
    let places = BTreeMap::from([("cell_prop".to_string(), 64)]);
    let mut native_cells = Catalog {
        models: vec![Model { pieces: vec![Piece::default()], ..Default::default() }],
        slots: vec![0; MAX_PARTS + 2],
        ..Default::default()
    };
    native_cells.bind_cells(&["cell_prop".into()], &places).unwrap();
    assert_eq!(native_cells.slots.len(), MAX_PARTS + 1);
    assert_eq!(native_cells.cells["cell_prop"], CellModel { slot: 0, places: 64 });

    let mut portable_cells = Catalog {
        models: vec![Model { pieces: vec![Piece::default()], ..Default::default() }],
        slots: vec![0; MAX_PARTS + 2],
        ..Default::default()
    };
    assert!(portable_cells.bind_cells_for(&["cell_prop".into()], &places, false).is_err());
}
