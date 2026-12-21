use super::*;
use crate::rig::View;
use world::Presentation;

fn project(entities: Value) -> Project {
    let mut p = world::fixtures::example();
    p.game.terrain = Some(world::Terrain::default());
    p.scene.entities = serde_json::from_value(entities).unwrap();
    p
}
fn camera() -> View {
    View {
        eye: vec3(0., 0., 10.),
        clip: Mat4::from_scale(Vec3::splat(0.05)),
        px: 700.,
        compact: false,
    }
}
fn triangle(manifest: &mut Manifest, stream: &mut Stream, name: &str) {
    let first = stream.indices.len();
    for pos in [Vec3::NEG_X, Vec3::X, Vec3::Y] {
        stream.indices.push(stream.vertices.len() as u32);
        stream
            .vertices
            .push(ModelVertex::new(pos, Vec3::Z, Vec2::ZERO));
    }
    manifest.visuals.models.push(Model {
        source: name.into(),
        pieces: vec![Piece::measure(stream, first).unwrap()],
        ..Default::default()
    });
}

#[test]
fn morph_weights_preserve_history_and_move_shadow_and_probe_geometry() {
    let p = project(
        json!([{"id":"shape","name":"Shape","components":{"Driver":{},"Visual":{"kind":"model","asset":"shape"}}}]),
    );
    let mut m = Manifest::default();
    let mut g = Stream::default();
    triangle(&mut m, &mut g, "shape");
    m.visuals.slots = vec![0];
    let model = &mut m.visuals.models[0];
    model.rig.nodes.push(Node {
        name: "face".into(),
        ..Default::default()
    });
    model.rig.morphs.insert(
        0,
        vec![MorphTarget {
            name: "up".into(),
            weight: 0.,
            wrinkle: [0.; 4],
        }],
    );
    model.pieces[0].node = Some(0);
    model.pieces[0].morph = Some(MorphSpan {
        vertex: 0,
        vertices: 3,
        first: 0,
        scales: vec![2.],
    });
    g.deltas = vec![MorphDelta::pack(Vec3::Y * 2., Vec3::ZERO, 2.); 3];
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    for (reset, now, old) in [
        (true, 0.5f32, 0.5f32),
        (false, -0.5, 0.5),
        (false, 0., -0.5),
        (false, 0., 0.),
        (true, 1., 1.),
    ] {
        let actor = Presentation {
            animation: Some(
                serde_json::from_value(
                    json!({"morphs":[{"node":"face","target":"up","weight":now}]}),
                )
                .unwrap(),
            ),
            ..Default::default()
        };
        plan.extract(&m.visuals, &camera(), 0., reset, true, 16, None, |_| {
            Some(actor.clone())
        });
        assert_eq!(plan.stats.morph_controls, 1);
        assert_eq!(plan.instances.len(), 2);
        assert_eq!(plan.instances[0].meta, plan.instances[1].meta);
        assert_eq!(plan.instances[0].meta[3] & 255, NO_LAYER);
        assert!((plan.proxies[0].min[1] - 2. * now).abs() < 0.03);
        let active = now != 0. || old != 0.;
        assert_eq!(plan.instances[0].meta[3] >> 8, active as u32);
        if active {
            assert_eq!(plan.morphs.rows[0], [0, 1, 3, 0]);
            assert_eq!(
                plan.morphs.rows[1],
                [8, 2f32.to_bits(), now.to_bits(), old.to_bits()]
            );
        } else {
            assert!(plan.morphs.rows.is_empty());
        }
    }
}

#[test]
fn child_follows_driver_through_static_ancestors_and_resets_motion_after_hide() {
    let p = project(json!([
        {"id":"root","name":"root","components":{"Driver":{}}},
        {"id":"link","name":"link","parent":"root","components":{"Transform":{"translation":[1,0,0]}}},
        {"id":"tip","name":"tip","parent":"link","components":{
            "Transform":{"translation":[0,2,0]},"Visual":{"translation":[0,1,0],"parts":[
                {"kind":"box","translation":[0,0,3],"emission":2},{"kind":"box","visible":false}
            ]}
        }}
    ]));
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut manifest, &mut stream, "box");
    manifest.visuals.slots = vec![0, 0];
    let mut planner = Planner::new(&p, &manifest, &mut stream).unwrap();
    let mut pose = Presentation {
        rotation: Quat::from_rotation_y(FRAC_PI_2).to_array(),
        scale: [2.; 3],
        translation: [2., 0., 0.],
        ..Default::default()
    };
    planner.extract(&manifest.visuals, &camera(), 0., true, true, 128, None, |id| {
        assert_eq!(id, "root");
        Some(pose.clone())
    });
    assert_eq!(planner.stats.submitted, 1);
    assert_eq!(planner.stats.shadow, 1);
    assert_eq!(planner.marks[0]["controller"], "root");
    let frame = planner.instances[0];
    assert_eq!(frame.meta[0], 2002);
    assert_eq!(frame.previous, frame.current);
    let origin = Vec3::from_array(frame.current.map(|v| v.w));
    assert!(origin.abs_diff_eq(vec3(8., 6., -2.), 0.0001));
    assert_eq!(planner.proxies[0].max[3], 2.);
    pose.translation[0] = 3.;
    planner.extract(&manifest.visuals, &camera(), 0., false, false, 128, None, |_| {
        Some(pose.clone())
    });
    assert_eq!(planner.instances[0].previous, frame.current);
    assert!((planner.instances[0].current[0].w - 9.).abs() < 0.0001);
    pose.visible = false;
    planner.extract(&manifest.visuals, &camera(), 0., false, false, 128, None, |_| {
        Some(pose.clone())
    });
    assert!(planner.instances.is_empty() && planner.proxies.is_empty());
    assert_eq!(planner.stats.hidden, 1);
    pose.visible = true;
    pose.translation[0] = 4.;
    planner.extract(&manifest.visuals, &camera(), 0., false, false, 128, None, |_| {
        Some(pose.clone())
    });
    assert_eq!(planner.instances[0].previous, planner.instances[0].current);
}

#[test]
fn translucency_sorts_back_to_front_and_proxy_overflow_prioritizes_emission() {
    let p = project(
        json!([{"id":"test","name":"test","components":{"Visual":{"parts":[
            {"kind":"box","opacity":0.72,"translation":[0,0,3],"castsShadow":false},
            {"kind":"box","opacity":0.68,"translation":[0,0,-2],"emission":80},
            {"kind":"box","opacity":0.21,"translation":[0,0,1]}
        ]}}}]),
    );
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut manifest, &mut stream, "box");
    manifest.visuals.slots = vec![0, 0, 0];
    let mut plan = Planner::new(&p, &manifest, &mut stream).unwrap();
    plan.extract(&manifest.visuals, &camera(), 0., true, false, 1, None, |_| None);
    assert!(plan.opaque.draws.is_empty());
    assert_eq!(plan.transparent.draws.len(), 1);
    assert_eq!(plan.transparent.draws[0].instances, 0..3);
    assert_eq!(plan.stats.transparent, 3);
    assert_eq!(
        plan.instances
            .iter()
            .take(3)
            .map(|v| v.current[2].w)
            .collect::<Vec<_>>(),
        [-2., 1., 3.]
    );
    assert_eq!(plan.stats.shadow, 2);
    assert_eq!(plan.proxies.len(), 1);
    assert_eq!(plan.stats.omitted_proxies, 1);
    assert_eq!(plan.proxies[0].max[3], 80.);
}

#[test]
fn animation_previous_pose_script_override_detail_and_camera_seek() {
    let p = project(
        json!([{"id":"rig","name":"Rig","components":{"Driver":{},"Visual":{"kind":"model","asset":"rig","clip":"move"}}}]),
    );
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut manifest, &mut stream, "rig");
    manifest.visuals.slots = vec![0];
    manifest.pages.push(scene::Page {
        id: 32,
        visual_vertices: 3,
        visual_indices: 3,
        ..Default::default()
    });
    let model = &mut manifest.visuals.models[0];
    model.detail = Some(Detail {
        page: 32,
        threshold: 95.,
        ranges: vec![[0, 3]],
    });
    model.pieces[0].skin = Some(0);
    model.rig.nodes.push(Node::default());
    model.rig.skins.push(Skin {
        joints: vec![0],
        inverse: vec![Mat4::IDENTITY.to_cols_array()],
    });
    model.rig.clips.push(Clip {
        name: "move".into(),
        length: 1.,
        channels: vec![Channel {
            node: 0,
            path: Path::Translation,
            curve: Curve::Linear,
            first: 0,
            count: 2,
        }],
    });
    stream.keys = vec![
        Key {
            time: 0.,
            value: [0.; 4],
        },
        Key {
            time: 1.,
            value: [2., 0., 0., 0.],
        },
    ];
    let mut plan = Planner::new(&p, &manifest, &mut stream).unwrap();
    let mut state = Presentation {
        clip: Some("move".into()),
        seconds: 0.25,
        ..Default::default()
    };
    plan.extract(&manifest.visuals, &camera(), 0., true, true, 32, None, |_| {
        Some(state.clone())
    });
    assert_eq!(plan.requests, BTreeSet::from([32]));
    assert_eq!(plan.stats.skinned, 1);
    assert_eq!(plan.instances[0].meta[1], 1);
    assert_eq!(plan.joints[0].current.w_axis.x, 0.5);
    assert_eq!(plan.joints[0].previous, plan.joints[0].current);
    plan.models[0].loaded = Some(3);
    state.seconds = 0.75;
    plan.extract(&manifest.visuals, &camera(), 0., false, false, 32, None, |_| {
        Some(state.clone())
    });
    assert_eq!(plan.joints[0].previous.w_axis.x, 0.5);
    assert_eq!(plan.joints[0].current.w_axis.x, 1.5);
    assert_eq!(plan.stats.high, 1);
    assert_eq!(plan.opaque.draws[0].indices, 3..6);
    state.seconds = 0.12;
    plan.extract(&manifest.visuals, &camera(), 0., true, false, 32, None, |_| {
        Some(state.clone())
    });
    assert_eq!(plan.joints[0].previous, plan.joints[0].current);
    state.clip = None;
    plan.extract(&manifest.visuals, &camera(), 0., false, false, 32, None, |_| {
        Some(state.clone())
    });
    assert_eq!(plan.joints[0].current, Mat4::IDENTITY);
    state.clip = Some("absent".into());
    plan.extract(&manifest.visuals, &camera(), 0., false, false, 32, None, |_| {
        Some(state.clone())
    });
    assert_eq!(plan.stats.missing_clips, 1);
    assert!(plan.requests.is_empty());
}

#[test]
fn many_textured_models_batch_by_geometry_and_keep_stable_instance_ids() {
    assert_eq!(std::mem::size_of::<Object>(), 160);
    assert_eq!(std::mem::size_of::<Joint>(), 128);
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    let mut entities = vec![];
    for id in 0..40u32 {
        let model = format!("model-{id}");
        triangle(&mut manifest, &mut stream, &model);
        manifest.visuals.models[id as usize].pieces[0]
            .material
            .texture = Some(50 + id);
        manifest.materials.push(material::Layer {
            digest: None,
            detail_edge: None,
            virtual_edge: None,
            id: model.clone(),
            slot: 50 + id,
            flags: material::MODEL,
            average: None,
            coverage: None,
            ..Default::default()
        });
        for k in 0..3 {
            manifest.visuals.slots.push(id);
            entities.push(json!({"id":format!("e-{id}-{k}"),"name":model,"components":{"Visual":{"kind":"model","asset":model,"translation":[k,0,0]}}}));
        }
    }
    let mut plan = Planner::new(&project(Value::Array(entities)), &manifest, &mut stream).unwrap();
    plan.extract(&manifest.visuals, &camera(), 0., true, false, 128, None, |_| None);
    assert_eq!(plan.stats.submitted, 120);
    assert_eq!(plan.opaque.draws.len(), 40);
    assert_eq!(plan.shadow.draws.len(), 40);
    let mut seen = BTreeSet::new();
    for instance in plan.instances.iter().take(120) {
        assert!(seen.insert(instance.meta[0]));
        assert_eq!(instance.meta[2], 50 + (instance.meta[0] - 2000) / 3);
    }
}

#[test]
fn named_surface_albedo_reaches_primitive_and_model_proxies() {
    let p = project(
        json!([{"id":"pair","name":"Pair","components":{"Visual":{"parts":[
            {"kind":"box","material":"tile"},
            {"kind":"model","asset":"ornament","material":"tile"}
        ]}}}]),
    );
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut manifest, &mut stream, "box");
    triangle(&mut manifest, &mut stream, "ornament");
    manifest.visuals.slots = vec![0, 1];
    manifest.visuals.models[1].pieces[0].material.average = [1., 0., 1.];
    manifest.materials.push(material::Layer {
        digest: None,
        detail_edge: None,
        virtual_edge: None,
        id: "tile".into(),
        slot: 12,
        flags: 0,
        average: Some([0.5, 0.25, 0.125]),
        coverage: None,
        ..Default::default()
    });
    let mut plan = Planner::new(&p, &manifest, &mut stream).unwrap();
    plan.extract(&manifest.visuals, &camera(), 0., true, false, 10, None, |_| None);
    assert_eq!(plan.proxies.len(), 2);
    for b in &plan.proxies {
        assert_eq!(b.albedo, [0.375, 0.1875, 0.09375, 0.]);
    }
}

#[test]
fn skin_occluders_follow_joints_and_mapped_emission_does_not_flood_probes() {
    let p = project(json!([{"id":"rig","name":"Rig","components":{
        "Driver":{},"Visual":{"kind":"model","asset":"rig","clip":"lift"}
    }}]));
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut manifest, &mut stream, "rig");
    manifest.visuals.slots = vec![0];
    manifest.materials.push(material::Layer {
        digest: None,
        detail_edge: None,
        virtual_edge: None,
        id: "emission".into(),
        slot: 3,
        flags: material::MODEL,
        average: None,
        coverage: None,
        ..Default::default()
    });
    for pos in [Vec3::NEG_X, Vec3::X, Vec3::Y] {
        stream.indices.push(stream.vertices.len() as u32);
        let mut vertex = ModelVertex::new(pos + Vec3::Y * 2., Vec3::Z, Vec2::ZERO);
        vertex.joints[0] = 1;
        stream.vertices.push(vertex);
    }
    let model = &mut manifest.visuals.models[0];
    let mut piece = Piece::measure(&stream, 0).unwrap();
    piece.skin = Some(0);
    piece.material.glow = [8., 4., 2.];
    piece.material.emissive_map = Some(3);
    piece.material.emissive_average = Some([0.05, 0.5, 0.3]);
    model.pieces[0] = piece;
    model.rig.nodes = vec![Node::default(), Node::default()];
    model.rig.skins.push(Skin {
        joints: vec![0, 1],
        inverse: vec![Mat4::IDENTITY.to_cols_array(); 2],
    });
    model.rig.clips.push(Clip {
        name: "lift".into(),
        length: 1.,
        channels: vec![Channel {
            node: 1,
            path: Path::Translation,
            curve: Curve::Linear,
            first: 0,
            count: 2,
        }],
    });
    stream.keys = vec![
        Key {
            time: 0.,
            value: [0.; 4],
        },
        Key {
            time: 1.,
            value: [0., 4., 0., 0.],
        },
    ];
    let mut plan = Planner::new(&p, &manifest, &mut stream).unwrap();
    let state = Presentation {
        clip: Some("lift".into()),
        seconds: 0.5,
        ..Default::default()
    };
    plan.extract(&manifest.visuals, &camera(), 0., true, false, 10, None, |_| {
        Some(state.clone())
    });
    assert_eq!(plan.proxies.len(), 2);
    assert_eq!(plan.proxies[0].max[1], 1.);
    assert_eq!(plan.proxies[1].min[1], 4.);
    assert_eq!(plan.proxies[1].max[3], 2.);
    // The triangle covers half the envelope. Its emitted power is independent.
    assert_eq!(plan.proxies[1].albedo, [0.2, 1., 0.3, -0.5]);
    assert_eq!(plan.instances[0].glow.truncate(), vec3(8., 4., 2.));
    let bright = plan.proxies[1].albedo;
    plan.extract(&manifest.visuals, &camera(), 0., false, false, 10, None, |_| {
        Some(Presentation {
            emission: 0.5,
            ..state.clone()
        })
    });
    assert_eq!(plan.proxies[1].albedo[..3], bright[..3]);
    assert_eq!(plan.proxies[1].albedo, bright);
    assert_eq!(plan.proxies[1].max[3], 1.);
    plan.extract(&manifest.visuals, &camera(), 0., false, false, 1, None, |_| {
        Some(state.clone())
    });
    assert_eq!(plan.proxies.len(), 1);
    assert_eq!(plan.proxies[0].min[1], 0.);
    assert_eq!(plan.proxies[0].max[1], 5.);
    assert!((plan.proxies[0].albedo[3] + 1. / 3.).abs() < 1e-6);
}

#[test]
fn cutout_threshold_and_actor_fade_are_independent() {
    let p = project(json!([{"id":"cutout","name":"Cutout","components":{
        "Driver":{},"Visual":{"kind":"model","asset":"leaf"}
    }}]));
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut manifest, &mut stream, "leaf");
    manifest.visuals.slots = vec![0];
    let finish = &mut manifest.visuals.models[0].pieces[0].material;
    finish.cutoff = 0.3;
    finish.color[3] = 0.5;
    let mut plan = Planner::new(&p, &manifest, &mut stream).unwrap();
    plan.extract(&manifest.visuals, &camera(), 0., true, false, 10, None, |_| {
        Some(Presentation::default())
    });
    assert_eq!(plan.stats.submitted, 1);
    assert_eq!(plan.stats.transparent, 0);
    assert_eq!(plan.instances[0].glow.w, 0.6);
    assert_eq!(plan.instances[0].tint.w, 1.);
    let fade = Presentation {
        opacity: 0.75,
        ..Default::default()
    };
    plan.extract(&manifest.visuals, &camera(), 0., false, false, 10, None, |_| {
        Some(fade.clone())
    });
    assert_eq!(plan.stats.transparent, 1);
    assert_eq!(plan.instances[0].glow.w, 0.6);
    assert_eq!(plan.instances[0].tint.w, 0.75);
    manifest.visuals.models[0].pieces[0].material.cutoff = 0.7;
    plan.extract(&manifest.visuals, &camera(), 0., false, false, 10, None, |_| {
        Some(fade.clone())
    });
    assert_eq!(plan.stats.submitted, 0);
    assert!(plan.proxies.is_empty() && plan.instances.is_empty());
}
#[test]
fn coating_and_pane_keep_layer_references_and_gi_visibility() {
    let p = project(
        json!([{"id":"facade","name":"Facade","components":{"Visual":{"parts":[
            {"kind":"model","asset":"panel"},
            {"kind":"model","asset":"panel","shading":{"family":"clearcoat","roughness":0.2}},
            {"kind":"model","asset":"panel","shading":{"family":"standard"}}
        ]}}}]),
    );
    let mut m = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut m, &mut stream, "panel");
    m.visuals.slots = vec![0, 0, 0];
    m.visuals.models[0].pieces[0].material.shading = Some(world::shading::Shading {
        family: world::shading::Family::Glass,
        ..Default::default()
    });
    let mut plan = Planner::new(&p, &m, &mut stream).unwrap();
    plan.extract(&m.visuals, &camera(), 0., true, false, 12, None, |_| None);
    assert_eq!(plan.stats.transparent, 1);
    assert_eq!(plan.stats.families, [1, 1, 1, 0, 0, 0, 0, 0]);
    assert!(
        plan.instances
            .iter()
            .all(|v| v.meta[2] & 255 == NO_LAYER && v.meta[3] == NO_LAYER)
    );
    assert_eq!(
        plan.instances[plan.transparent.draws[0].instances.start as usize].meta[2] >> 8 & 7,
        2
    );
    assert_eq!(
        plan.proxies
            .iter()
            .filter(|b| b.albedo[3] < 0. && b.albedo[3] > -0.22)
            .count(),
        1
    );
}

#[path="visual_clock_tests.rs"]
mod shared_clocks;
#[test]
fn skin_region_preserves_solid_walls_but_does_not_fill_empty_space() {
    let quad = |region: &mut SkinRegion, p: Vec3, a: Vec3, b: Vec3| {
        region.add(p, p + a, p + b);
        region.add(p + b, p + a, p + a + b);
    };
    for scale in [0.125, 1., 32.] {
        let mut patch = SkinRegion::default();
        let dx = vec3(2. * scale, 0., 0.);
        let dy = vec3(0., 3. * scale, 0.);
        let dz = vec3(0., 0., scale);
        quad(&mut patch, Vec3::ZERO, dx, dy);
        assert_eq!(patch.coverage(), 1.);
        for (a, b, c) in [(dx, dy, dz), (dx, dz, dy), (dy, dz, dx)] {
            quad(&mut patch, c, b, a);
            quad(&mut patch, Vec3::ZERO, a, b);
        }
        assert_eq!(patch.coverage(), 1.);
        let mut pair = SkinRegion::default();
        quad(&mut pair, Vec3::ZERO, dx, dy);
        quad(&mut pair, 15. * dx, dx, -dy);
        assert_eq!(pair.coverage(), 1. / 16.);
        let mut empty = SkinRegion::default();
        empty.add(Vec3::ZERO, dx, dx);
        assert_eq!(empty.coverage(), 0.);
    }
}

#[test]
fn skinned_proxy_coverage_tracks_detail_without_losing_coarse_culling_bounds() {
    let mut m = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut m, &mut stream, "beam");
    let model = &mut m.visuals.models[0];
    model.rig.nodes = vec![Node::default()];
    model.rig.skins.push(Skin {
        joints: vec![0],
        inverse: vec![Mat4::IDENTITY.to_cols_array()],
    });
    model.pieces[0].skin = Some(0);
    let piece = &model.pieces[0];
    let mut volume = Volume::new(piece, &stream, model);
    assert_eq!(volume.coverage, 0.5);
    let previous = volume.bones[0].1;
    for x in [0., 15.] {
        for pos in [Vec3::ZERO, Vec3::X, Vec3::Y] {
            stream.indices.push(stream.vertices.len() as u32);
            stream.vertices.push(ModelVertex::new(
                pos + x * Vec3::X, Vec3::Z, Vec2::ZERO
            ));
        }
    }
    volume.include_skin(piece, &stream, model, [3, 6]);
    assert_eq!(volume.coverage, 1. / 16.);
    assert_eq!(volume.occluders.len(), 1);
    assert_eq!(volume.occluders[0].2, volume.coverage);
    assert_eq!(volume.bones[0].1.lo, previous.lo);
    assert_eq!(volume.bones[0].1.hi, vec3(16., 1., 0.));
}

#[test]
fn static_opaque_parts_are_traced_and_flag_their_proxies() {
    let p = project(json!([
        {"id":"still","name":"Still","components":{"Visual":{"kind":"model","asset":"shape","color":"#ff0000"}}},
        {"id":"driven","name":"Driven","components":{"Driver":{},"Visual":{"kind":"model","asset":"shape"}}},
        {"id":"glass","name":"Glass","components":{"Visual":{"kind":"model","asset":"shape","opacity":0.5}}}
    ]));
    let mut m = Manifest::default();
    let mut g = Stream::default();
    triangle(&mut m, &mut g, "shape");
    m.visuals.slots = vec![0, 0, 0];
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    let none = art::trace::Cooked::default();
    let library = plan.trace(&m.visuals, &none, &g, crate::traced::VISUAL_ROWS);
    // One instance of one model: the driven and the half-opaque parts keep
    // their box proxies alone.
    assert_eq!((library.instances.len(), library.models.len(), library.cooked), (1, 1, 0));
    let flags: Vec<_> = plan.roots.iter().map(|r| r.parts[0].traced.clone()).collect();
    assert_eq!(flags, [vec![true], vec![false], vec![false]]);
    assert_eq!(plan.trace(&m.visuals, &none, &g, 0).instances.len(), 0);
    // The cooker ships the shape of the still part's tree alone, and the
    // planner fits it to the same rows.
    let base = scene::Geometry { visuals: std::mem::take(&mut g), ..Default::default() };
    let cooked = art::trace::cook(&p, &m.visuals, &base);
    assert_eq!(cooked.models.iter().map(|c| (c.slot, c.imported, c.pieces.clone())).collect::<Vec<_>>(), [(0, true, vec![true])]);
    let g = base.visuals;
    let fitted = plan.trace(&m.visuals, &cooked, &g, crate::traced::VISUAL_ROWS);
    assert_eq!((fitted.cooked, fitted.models[0].rows.clone()), (1, library.models[0].rows.clone()));
    plan.extract(&m.visuals, &camera(), 0., true, true, 128, None, |_| None);
    let still = plan.roots.iter().find(|r| r.id == "still").unwrap().tag as f32;
    let glows: Vec<_> = plan.proxies.iter().map(|b| (b.min[3] == still, b.max[3] < 0.)).collect();
    assert!(!glows.is_empty() && glows.iter().all(|&(mine, flagged)| mine == flagged));
}

#[test]
fn chunked_static_model_culls_sky_view_shadows_and_material_demand_and_sorts_front_to_back() {
    let p = project(json!([
        {"id":"village","name":"Village","components":{"Visual":{"kind":"model","asset":"village"}}}
    ]));
    let mut m = Manifest::default();
    let mut g = Stream::default();
    let mut pieces = Vec::new();
    // Place 4 textured opaque ground chunks in far-to-near order to prove
    // front-to-back sorting actively reorders draws:
    //  0: far-front   (z = -180, beyond close shadow range 75 m)
    //  1: mid-front   (z = -50)
    //  2: near-front  (z = -15)
    //  3: behind-cam  (z = +40)
    for (idx, z) in [-180.0f32, -50.0, -15.0, 40.0].into_iter().enumerate() {
        let first = g.indices.len();
        let x0 = idx as f32 * 0.1;
        for pos in [
            vec3(-5. + x0, 0., z - 5.),
            vec3(5. + x0, 0., z - 5.),
            vec3(0. + x0, 0.2, z + 5.),
        ] {
            g.indices.push(g.vertices.len() as u32);
            g.vertices.push(ModelVertex::new(pos, Vec3::Y, Vec2::ZERO));
        }
        let mut piece = Piece::measure(&g, first).unwrap();
        piece.material.texture = Some(0);
        pieces.push(piece);
    }
    m.materials.push(material::Layer {
        id: "stone".into(),
        slot: 0,
        flags: material::MODEL,
        ..Default::default()
    });
    m.visuals.models.push(Model {
        source: "village".into(),
        pieces,
        ..Default::default()
    });
    m.visuals.slots = vec![0];
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    // 1. Looking straight up at empty sky from y = 2: 0 forward draws, 0 material demand,
    //    and the 180 m chunk is excluded from close shadows.
    let eye = vec3(0., 2., 0.);
    let sky = View {
        eye,
        clip: Mat4::perspective_rh(0.85, 1.78, 0.1, 350.) * Mat4::look_at_rh(eye, eye + Vec3::Y * 100., Vec3::NEG_Z),
        px: 760.,
        compact: false,
    };
    plan.extract(&m.visuals, &sky, 0., true, false, 128, None, |_| None);
    assert_eq!(plan.opaque.draws.len(), 0);
    assert_eq!(plan.stats.submitted, 0);
    assert_eq!(plan.demand.scores[0], 0.);
    // Only the 3 chunks within 75 m shadow range (z = -15, -50, +40) cast near shadows; z = -180 is culled.
    assert_eq!(plan.stats.shadow, 3);
    // 2. Looking along -Z: behind-camera chunk (+40) is culled; the 3 visible chunks
    //    (-15, -50, -180) draw in front-to-back order!
    let forward = View {
        eye,
        clip: Mat4::perspective_rh(0.85, 1.78, 0.1, 350.) * Mat4::look_at_rh(eye, vec3(0., 2., -100.), Vec3::Y),
        px: 760.,
        compact: false,
    };
    plan.extract(&m.visuals, &forward, 0., false, false, 128, None, |_| None);
    assert_eq!(plan.stats.submitted, 3);
    assert!(plan.demand.scores[0] > 0.);
    let starts: Vec<u32> = plan.opaque.draws.iter().map(|d| d.indices.start).collect();
    // Sorted front-to-back: Piece 2 (first=6, z=-15), Piece 1 (first=3, z=-50), Piece 0 (first=0, z=-180)
    assert_eq!(starts, [6, 3, 0]);
}

#[test]
fn sun_cascade_frustum_culling_and_dirty_invalidation_track_moving_and_fading_casters() {
    use crate::cascades::{Action, CASCADES, DETAIL_CASCADE, DETAIL_WIDTH, Frustum, matrix, reach};
    let sun = vec3(0.54, 0.91, 0.34).normalize();
    let side = sun.cross(Vec3::Y).normalize();
    // Place casters at: center (detail+near+far+dist), 7m sideways (near+far+dist),
    // 40m sideways (far+dist), 200m sideways (dist1 only), plus a driven fading tree
    // at 6m sideways and a skinned character at 5m sideways.
    let p_mid = side * 7.;
    let p_far = side * 40.;
    let p_wide = side * 200.;
    let p_tree = side * 6.;
    let p_actor = side * 5.;
    let proj = project(json!([
        {"id":"center","name":"Center","components":{"Transform":{"translation":[0,0,0]},"Visual":{"kind":"model","asset":"box"}}},
        {"id":"mid","name":"Mid","components":{"Transform":{"translation":[p_mid.x,0,p_mid.z]},"Visual":{"kind":"model","asset":"box"}}},
        {"id":"far","name":"Far","components":{"Transform":{"translation":[p_far.x,0,p_far.z]},"Visual":{"kind":"model","asset":"box"}}},
        {"id":"wide","name":"Wide","components":{"Transform":{"translation":[p_wide.x,0,p_wide.z]},"Visual":{"kind":"model","asset":"box"}}},
        {"id":"tree","name":"Tree","components":{"Driver":{},"Transform":{"translation":[p_tree.x,0,p_tree.z]},"Visual":{"kind":"model","asset":"box"}}},
        {"id":"actor","name":"Actor","components":{"Driver":{},"Transform":{"translation":[p_actor.x,0,p_actor.z]},"Visual":{"kind":"model","asset":"rig","clip":"move"}}}
    ]));
    let mut m = Manifest::default();
    let mut g = Stream::default();
    triangle(&mut m, &mut g, "box");
    triangle(&mut m, &mut g, "rig");
    let rig = &mut m.visuals.models[1];
    rig.pieces[0].skin = Some(0);
    rig.rig.nodes.push(Node::default());
    rig.rig.skins.push(Skin { joints: vec![0], inverse: vec![Mat4::IDENTITY.to_cols_array()] });
    rig.rig.clips.push(Clip {
        name: "move".into(),
        length: 1.,
        channels: vec![Channel { node: 0, path: Path::Translation, curve: Curve::Linear, first: 0, count: 2 }],
    });
    g.keys = vec![Key { time: 0., value: [0.; 4] }, Key { time: 1., value: [0., 0.5, 0., 0.] }];
    m.visuals.slots = vec![0, 0, 0, 0, 0, 1];
    let mut plan = Planner::new(&proj, &m, &mut g).unwrap();
    let frustums = [
        Frustum::from_clip(matrix(Vec3::ZERO, sun, 18., 2048, 118.)),
        Frustum::from_clip(matrix(Vec3::ZERO, sun, 148., 2048, 118.)),
        Frustum::from_clip(matrix(Vec3::ZERO, sun, 384., 2048, reach(384.))),
        Frustum::from_clip(matrix(Vec3::ZERO, sun, 1024., 2048, reach(1024.))),
        Frustum::from_clip(matrix(Vec3::ZERO, sun, DETAIL_WIDTH, 2048, 118.)),
    ];
    plan.sun_frustums = Some(frustums);
    let mut tree_pose = Presentation { translation: [p_tree.x, 0., p_tree.z], opacity: 1., ..Default::default() };
    let mut actor_pose = Presentation { translation: [p_actor.x, 0., p_actor.z], clip: Some("move".into()), seconds: 0.1, ..Default::default() };

    // Frame 0 (reset): verify strict per-cascade frustum culling.
    plan.extract(&m.visuals, &camera(), 0., true, false, 64, None, |id| match id {
        "tree" => Some(tree_pose.clone()),
        "actor" => Some(actor_pose.clone()),
        _ => None,
    });
    // Detail (8 m, half=4 m): only `center` hits; mid(7m), far(40m), wide(200m), tree(6m), actor(5m) are culled!
    assert_eq!((plan.sun_static_count[DETAIL_CASCADE], plan.sun_dynamic_count[DETAIL_CASCADE]), (1, 0));
    // Near (18 m, half=9 m): center + mid + tree static (3), actor dynamic (1); far(40m) and wide(200m) culled!
    assert_eq!((plan.sun_static_count[0], plan.sun_dynamic_count[0]), (3, 1));
    // Far (148 m, half=74 m): center + mid + far + tree static (4), actor dynamic (1); wide(200m) culled!
    assert_eq!((plan.sun_static_count[1], plan.sun_dynamic_count[1]), (4, 1));
    // Distant 0 (384 m, half=192 m): wide(200m) still culled!
    assert_eq!((plan.sun_static_count[2], plan.sun_dynamic_count[2]), (4, 1));
    // Distant 1 (1024 m, half=512 m): all 5 static + 1 dynamic hit!
    assert_eq!((plan.sun_static_count[3], plan.sun_dynamic_count[3]), (5, 1));
    let h0_static = plan.sun_static_hash;
    let h0_dynamic = plan.sun_dynamic_hash;
    plan.commit_shadow_batches([Action::Full; CASCADES]);
    assert_eq!(plan.sun_unique_drawn, 6);

    // Frame 1: actor animates (`seconds: 0.2`) while static scene & tree stay unchanged.
    actor_pose.seconds = 0.2;
    plan.extract(&m.visuals, &camera(), 0.1, false, false, 64, None, |id| match id {
        "tree" => Some(tree_pose.clone()),
        "actor" => Some(actor_pose.clone()),
        _ => None,
    });
    assert_eq!(plan.sun_static_hash, h0_static, "animating actor must not dirty static hash");
    assert_eq!(plan.sun_dynamic_hash[DETAIL_CASCADE], h0_dynamic[DETAIL_CASCADE], "culled actor must not dirty detail");
    for k in 0..4 {
        assert_ne!(plan.sun_dynamic_hash[k], h0_dynamic[k], "animating actor must dirty dynamic hash of cascade {k}");
    }
    // Skip detail, compose near..dist1: zero static shadow instances committed!
    let base_instances = plan.instances.len();
    plan.commit_shadow_batches([
        Action::ComposeOverStatic,
        Action::ComposeOverStatic,
        Action::ComposeOverStatic,
        Action::ComposeOverStatic,
        Action::Skip,
    ]);
    assert_eq!(plan.instances.len() - base_instances, 4, "only 4 dynamic actor instances should be committed");
    assert_eq!(plan.sun_unique_drawn, 1);
    assert_eq!(plan.sun_drawn_parts[DETAIL_CASCADE], 0);

    // Frame 2: driven tree begins fading (`opacity: 0.7`) -> immediately invalidates static hash
    // and promotes tree to dynamic so subsequent fade frames reuse static cache!
    tree_pose.opacity = 0.7;
    plan.extract(&m.visuals, &camera(), 0.2, false, false, 64, None, |id| match id {
        "tree" => Some(tree_pose.clone()),
        "actor" => Some(actor_pose.clone()),
        _ => None,
    });
    for k in 0..4 {
        assert_ne!(plan.sun_static_hash[k], h0_static[k], "fading tree must immediately invalidate static hash of cascade {k}");
        assert_eq!(plan.sun_dynamic_count[k], 2, "fading tree must promote to dynamic in cascade {k}");
    }
    let h_after_promote_static = plan.sun_static_hash;
    let h_fade_70_dynamic = plan.sun_dynamic_hash;

    // Frame 3: tree keeps fading (`opacity: 0.4`) -> static hash holds steady, dynamic hash updates!
    tree_pose.opacity = 0.4;
    plan.extract(&m.visuals, &camera(), 0.3, false, false, 64, None, |id| match id {
        "tree" => Some(tree_pose.clone()),
        "actor" => Some(actor_pose.clone()),
        _ => None,
    });
    assert_eq!(plan.sun_static_hash, h_after_promote_static);
    assert_ne!(plan.sun_dynamic_hash[0], h_fade_70_dynamic[0]);

    // Frame 4: tree fades completely away (`opacity: 0.0`) -> dynamic count drops back to 1 (no stale shadow!).
    tree_pose.opacity = 0.0;
    plan.extract(&m.visuals, &camera(), 0.4, false, false, 64, None, |id| match id {
        "tree" => Some(tree_pose.clone()),
        "actor" => Some(actor_pose.clone()),
        _ => None,
    });
    assert_eq!(plan.sun_static_hash, h_after_promote_static);
    assert_eq!(plan.sun_dynamic_count[0], 1);
}

#[test]
fn opaque_batch_splits_solid_before_masked_and_sorts_front_to_back() {
    let make = |start, program, masked, distance, tag: u32| {
        let mut object = Object::zeroed();
        object.meta[0] = tag;
        Pending { start, count: 3, distance, object, program, masked }
    };
    let mut batch = Batch::default();
    batch.pending.extend([
        // Same mesh (start=20) with both solid (at different distances) and masked copies.
        make(20, Program::Plain, true, 1., 10),
        make(20, Program::Plain, false, 9., 11),
        make(20, Program::Plain, false, 4., 12),
        // Farther solid mesh (start=10) orders after closer solid mesh (start=20).
        make(10, Program::Plain, false, 25., 13),
        make(10, Program::Plain, false, 16., 14),
        // Deep program with one solid and one masked draw.
        make(40, Program::Deep, true, 2., 15),
        make(30, Program::Deep, false, 5., 16),
    ]);
    let mut instances = vec![];
    batch.compile(&mut instances, false);
    let summary = |draws: &[Draw]| {
        draws.iter().map(|d| {
            let tags: Vec<u32> = instances[d.instances.start as usize..d.instances.end as usize]
                .iter()
                .map(|o| o.meta[0])
                .collect();
            (d.indices.start, d.masked, tags)
        }).collect::<Vec<_>>()
    };
    // Solid precedes masked within Plain; groups and instances sort front-to-back
    // (start=20 at d=4 before start=10 at d=16; within each mesh: 12 before 11, 14 before 13).
    assert_eq!(
        summary(batch.slice(Program::Plain, false)),
        vec![(20, false, vec![12, 11]), (10, false, vec![14, 13])]
    );
    assert_eq!(summary(batch.slice(Program::Plain, true)), vec![(20, true, vec![10])]);
    assert_eq!(
        summary(batch.of(Program::Plain)),
        vec![(20, false, vec![12, 11]), (10, false, vec![14, 13]), (20, true, vec![10])]
    );
    assert_eq!(summary(batch.slice(Program::Deep, false)), vec![(30, false, vec![16])]);
    assert_eq!(summary(batch.slice(Program::Deep, true)), vec![(40, true, vec![15])]);
    assert!(batch.slice(Program::Living, false).is_empty());
    assert!(batch.slice(Program::Living, true).is_empty());
}

#[test]
fn solid_prepass_classification_respects_cutoff_and_low_vertex_alpha() {
    let p = project(json!([
        {"id":"solid","name":"Solid","components":{"Visual":{"kind":"model","asset":"solid"}}},
        {"id":"cutout","name":"Cutout","components":{"Visual":{"kind":"model","asset":"cutout"}}},
        {"id":"lowalpha","name":"LowAlpha","components":{"Visual":{"kind":"model","asset":"lowalpha"}}}
    ]));
    let mut m = Manifest::default();
    let mut g = Stream::default();
    triangle(&mut m, &mut g, "solid");
    triangle(&mut m, &mut g, "cutout");
    triangle(&mut m, &mut g, "lowalpha");
    m.visuals.slots = vec![0, 1, 2];
    m.visuals.models[1].pieces[0].material.cutoff = 0.5;
    // Mark one vertex of `lowalpha` with alpha = 1 (< 2/255 < 0.005).
    g.vertices[6].color[3] = 1;
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    assert!(!plan.models[0].volume[0].has_low_alpha);
    assert!(!plan.models[1].volume[0].has_low_alpha);
    assert!(plan.models[2].volume[0].has_low_alpha);
    plan.extract(&m.visuals, &camera(), 0., true, false, 16, None, |_| None);
    assert_eq!(plan.opaque.slice(Program::Plain, false).len(), 1);
    assert_eq!(plan.opaque.slice(Program::Plain, true).len(), 2);

    // Detail vertices with alpha < 2 also promote a solid piece to masked.
    let mut detail = Stream::default();
    for (k, pos) in [Vec3::NEG_X, Vec3::X, Vec3::Y].into_iter().enumerate() {
        detail.indices.push(k as u32);
        let mut v = ModelVertex::new(pos, Vec3::Z, Vec2::ZERO);
        if k == 2 { v.color[3] = 0; }
        detail.vertices.push(v);
    }
    plan.models[0].volume[0].include_alpha(&detail, [0, 3]);
    assert!(plan.models[0].volume[0].has_low_alpha);
    plan.extract(&m.visuals, &camera(), 0., false, false, 16, None, |_| None);
    assert!(plan.opaque.slice(Program::Plain, false).is_empty());
    assert_eq!(plan.opaque.slice(Program::Plain, true).len(), 3);
}

#[test]
fn per_instance_section_mask_hides_damaged_pieces_from_draws_proxies_and_shadows() {
    let p = project(json!([
        {"id":"bldg","name":"Building","components":{"Driver":{},"Visual":{"kind":"model","asset":"bldg"}}}
    ]));
    let mut m = Manifest::default();
    let mut g = Stream::default();
    let mut pieces = Vec::new();
    for offset in [Vec3::new(-2., 0., 0.), Vec3::new(0., 0., 0.), Vec3::new(2., 0., 0.)] {
        let first = g.indices.len();
        for pos in [Vec3::NEG_X, Vec3::X, Vec3::Y] {
            g.indices.push(g.vertices.len() as u32);
            g.vertices.push(ModelVertex::new(pos + offset, Vec3::Z, Vec2::ZERO));
        }
        pieces.push(Piece::measure(&g, first).unwrap());
    }
    m.visuals.models.push(Model {
        source: "bldg".into(),
        pieces,
        ..Default::default()
    });
    m.visuals.slots = vec![0];
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();

    // All 3 sections visible by default.
    let intact = Presentation::default();
    plan.extract(&m.visuals, &camera(), 0., true, false, 16, None, |_| Some(intact.clone()));
    assert_eq!(plan.opaque.of(Program::Plain).len(), 3);
    assert_eq!(plan.proxies.len(), 3);

    // Mask out section 0 and section 2 (leave only bit 1 set).
    let breached = Presentation { section_mask: 1u32 << 1, ..Default::default() };
    plan.extract(&m.visuals, &camera(), 0., false, false, 16, None, |_| Some(breached.clone()));
    assert_eq!(plan.opaque.of(Program::Plain).len(), 1);
    assert_eq!(plan.proxies.len(), 1);
}
