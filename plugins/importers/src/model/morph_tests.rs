//! Original generated rigs. The same GLB and ASCII FBX fixtures exercise the
//! public import and derivative paths with no external assets.
use super::*;

fn expressive_panel() -> (Value, Vec<u8>) {
    let (mut metadata, bytes) = animated_panel(false);
    let mut f = Document {
        data: bytes,
        views: metadata["bufferViews"].take().as_array().unwrap().clone(),
        accessors: metadata["accessors"].take().as_array().unwrap().clone(),
    };
    let s = f.bytes(&[2u8, 3]);
    let v = f.bytes(bytemuck::cast_slice(&[[0f32, 0., 1.]; 2]));
    let shape = f.accessors.len();
    f.accessors.push(json!({"componentType":5126,"count":4,"type":"VEC3",
        "sparse":{"count":2,"indices":{"bufferView":s,"componentType":5121},"values":{"bufferView":v}}}));
    let normal = f.add("VEC3", 5126, &[[1f32, 0., -1.]; 4]);
    let dx = f.add("VEC3", 5126, &[[2f32, 0., 0.]; 4]);
    // Five targets need two packed key tracks. The middle rows are cubic
    // values, all other rows are derivatives, in units per second.
    let samples = [
        [0f32; 5],
        [0.; 5],
        [2., 0., 0., 0., 0.],
        [0.; 5],
        [1., 0., 0., 0., 1.],
        [0.; 5],
    ];
    let output = f.add("SCALAR", 5126, samples.as_flattened());
    metadata["nodes"][0]["weights"] = json!([0.25, 0., 0., 0., 0.]);
    metadata["meshes"][0]["weights"] = json!([0.5, 0., 0., 0., 0.]);
    metadata["meshes"][0]["extras"] = json!({"targetNames":["up","a","b","c","right"]});
    metadata["meshes"][0]["primitives"][0]["targets"] = json!([
        {"POSITION":shape,"NORMAL":normal},{"POSITION":shape},{"POSITION":shape},{"POSITION":shape},{"POSITION":dx}
    ]);
    let time = metadata["animations"][0]["samplers"][0]["input"].clone();
    metadata["animations"][0]["samplers"]
        .as_array_mut()
        .unwrap()
        .push(json!({"input":time,"output":output,"interpolation":"CUBICSPLINE"}));
    metadata["animations"][0]["channels"]
        .as_array_mut()
        .unwrap()
        .push(json!({"sampler":1,"target":{"node":0,"path":"weights"}}));
    metadata["buffers"][0]["byteLength"] = json!(f.data.len());
    metadata["bufferViews"] = json!(f.views);
    metadata["accessors"] = json!(f.accessors);
    (metadata, f.data)
}

#[test]
fn morph_sparse_defaults_cubic_and_skinned_pose_round_trip() {
    let bytes = glb(expressive_panel());
    let (data, report) = import_local("shape.glb", &bytes, &Value::Null).unwrap();
    assert_eq!(report["morphTargets"], 5);
    assert_eq!(report["morphBytes"], 240);
    let a = Package::read(&data).unwrap().imported;
    let p = &a.model.pieces[0];
    let g = &a.stream;
    let rig = &a.model.rig;
    let mut pose = Pose::default();
    rig.sample(&g.keys, None, 0., false, &mut pose);
    assert_eq!(pose.weights(Some(0)), &[0.25, 0., 0., 0., 0.]);
    assert_eq!(rig.morph_index(0, "right"), Some(4));
    assert_eq!(rig.morph_index(0, "#4"), Some(4));
    for (time, expected, last) in [(0., 0., 0.), (1., 1., 1.), (0.5, 0.75, 0.5)] {
        rig.sample(&g.keys, Some(0), time, false, &mut pose);
        assert_eq!(pose.weights(p.node), &[expected, 0., 0., 0., last]);
        for (j, v) in g.vertices.iter().enumerate() {
            let (point, n) = p.deformed(g, true, j as u32, &pose);
            let expected_point =
                Vec3::from_array(v.pos) + Vec3::X * (last * 2.) + Vec3::Z * (expected * v.pos[1]);
            assert!(point.abs_diff_eq(expected_point, 1e-4));
            assert!(n.abs_diff_eq(Vec3::new(expected, 0., 1. - expected).normalize(), 1e-4));
        }
        assert!((pose.joints[1].w_axis.y - time * 2.).abs() < 1e-5);
    }
    let off = convert("shape.glb", &bytes, &json!({"morphs":false})).unwrap();
    assert!(off.imported.stream.deltas.is_empty() && off.imported.model.rig.morphs.is_empty());
    assert_eq!(off.imported.model.rig.clips[0].channels.len(), 1);
}

#[test]
fn morph_rejects_invalid_sparse_offsets_channels_and_spans() {
    assert!(
        convert(
            "shape.glb",
            &glb(expressive_panel()),
            &json!({"morphs":"false"})
        )
        .is_err()
    );
    let mut f = expressive_panel();
    f.0["nodes"][0]["weights"] = json!([1., 2.]);
    assert!(convert("shape.glb", &glb(f), &Value::Null).is_err());
    let mut f = expressive_panel();
    let d = &f.0;
    let shape = d["meshes"][0]["primitives"][0]["targets"][0]["POSITION"]
        .as_u64()
        .unwrap() as usize;
    let view = d["accessors"][shape]["sparse"]["indices"]["bufferView"]
        .as_u64()
        .unwrap() as usize;
    let offset = d["bufferViews"][view]["byteOffset"].as_u64().unwrap() as usize;
    f.1[offset + 1] = 2;
    assert!(convert("shape.glb", &glb(f), &Value::Null).is_err());
    let mut a = convert("shape.glb", &glb(expressive_panel()), &Value::Null)
        .unwrap()
        .imported;
    a.model.pieces[0].morph.as_mut().unwrap().first = 1;
    assert!(a.model.validate(&a.stream).is_err());
    a.model.pieces[0].morph.as_mut().unwrap().first = 0;
    a.model.rig.clips[0].channels[1].path = Path::Weights(6);
    assert!(a.model.validate(&a.stream).is_err());
}

#[test]
fn morph_preparation_rebuilds_and_retains_channels_across_seams_and_re_rigging() {
    let bytes = glb(expressive_panel());
    let result = convert(
        "shape.glb",
        &bytes,
        &json!({
            "topology":{"mode":"rebuild","flips":false,"normals":true},
            "uv":{"padding":2,"bake":false},"coarseTriangles":2,"threshold":80,
            "rig":{"type":"chain","segments":3,"replace":true,"testPose":false},
            "animations":[{"name":"signal","channels":[{"node":"panel","path":"weights",
                "curve":"step","times":[0.,0.5],"values":[[0.,0.,0.,0.,0.],[0.,0.,0.,0.,1.]]}]}]
        }),
    )
    .unwrap();
    let a = Package::read(&result.encode().unwrap()).unwrap().imported;
    assert_eq!(a.model.rig.morph_count(), 5);
    assert_eq!(a.model.rig.joint_count(), 3);
    assert!(a.model.detail.is_some());
    let p = &a.model.pieces[0];
    let mut pose = Pose::default();
    for (t, offset) in [(0.499, 0.), (0.5, 2.)] {
        a.model
            .rig
            .sample(&a.stream.keys, Some(0), t, false, &mut pose);
        for (fine, g) in [(true, &a.detail), (false, &a.stream)] {
            for &i in &g.indices {
                let (x, _) = p.deformed(g, fine, i, &pose);
                assert!((x.x - g.vertices[i as usize].pos[0] - offset).abs() < 0.0001);
            }
        }
    }
}

#[test]
fn morph_fbx_sparse_shape_weights_bake_at_source_units() {
    let mut text = std::str::from_utf8(FBX).unwrap().to_owned();
    text = text.replace(
        "Objects: {",
        r#"Objects: {
    Deformer: 420, "Deformer::Expressions", "BlendShape" {
        Version: 100
    }
    Deformer: 421, "SubDeformer::Lift", "BlendShapeChannel" {
        Version: 100
        Properties70: {
            P: "DeformPercent", "Number", "", "A",25
        }
        DeformPercent: 25
        FullWeights: *1 { a: 100 }
    }
    Geometry: 422, "Geometry::Lift", "Shape" {
        Version: 100
        Indexes: *2 { a: 2,3 }
        Vertices: *6 { a: 0,0,100,0,0,100 }
    }
    AnimationCurveNode: 430, "AnimCurveNode::DeformPercent", "" {
        Properties70: {
            P: "d|DeformPercent", "Number", "", "A",0
        }
    }
    AnimationCurve: 431, "AnimCurve::DeformPercent", "" {
        Default: 0
        KeyVer: 4008
        KeyTime: *2 { a: 0,46186158000 }
        KeyValueFloat: *2 { a: 0,100 }
        KeyAttrFlags: *2 { a: 4,4 }
        KeyAttrDataFloat: *8 { a: 0,0,0,0,0,0,0,0 }
        KeyAttrRefCount: *2 { a: 1,1 }
    }
"#,
    );
    text = text.replace(
        "Connections: {",
        r#"Connections: {
    C: "OO",420,100
    C: "OO",421,420
    C: "OO",422,421
    C: "OO",430,301
    C: "OP",430,421,"DeformPercent"
    C: "OP",431,430,"d|DeformPercent"
"#,
    );
    let result = convert("panel.fbx", text.as_bytes(), &json!({"fps":20})).unwrap();
    let a = &result.imported;
    let p = &a.model.pieces[0];
    let rig = &a.model.rig;
    assert_eq!(rig.morph_count(), 1);
    let mut pose = Pose::default();
    for (clip, time, weight) in [
        (None, 0., 0.25),
        (Some(0), 0., 0.),
        (Some(0), 0.65, 0.65),
        (Some(0), 1., 1.),
    ] {
        rig.sample(&a.stream.keys, clip, time, false, &mut pose);
        assert!(
            (pose.weights(p.node)[0] - weight).abs() < 1e-5,
            "{clip:?} at {time} produced {:?}",
            pose.morphs
        );
        let peak = a
            .stream
            .indices
            .iter()
            .map(|&j| p.deformed(&a.stream, false, j, &pose).0)
            .map(|x| pose.world[p.node.unwrap()].transform_point3(x).z.abs())
            .fold(0., f32::max);
        assert!(
            (peak - weight).abs() < 1e-4,
            "FBX unit conversion {peak} != {weight}"
        );
    }
}

/// The import is shared by every project. Whether a scene can carry a model
/// is up to the project that places it.
#[test]
fn a_model_above_the_portable_blend_shape_limit_is_kept_for_native_projects() {
    let mut a = convert("shape.glb", &glb(expressive_panel()), &Value::Null).unwrap();
    let records = MAX_MORPH_DELTAS + 1;
    a.imported.stream.deltas.resize(records, MorphDelta::default());
    let back = Package::read(&a.encode().unwrap()).unwrap();
    assert_eq!(back.imported.stream.deltas.len(), records);

    bundle::check_records("crowd", records, NATIVE_MAX_KEYS, true).unwrap();
    assert!(bundle::check_records("crowd", NATIVE_MAX_MORPH_DELTAS + 1, 0, true).is_err());
    assert!(bundle::check_records("crowd", 0, NATIVE_MAX_KEYS + 1, true).is_err());
    let error = bundle::check_records("crowd", records, 0, false).unwrap_err().to_string();
    assert!(error.contains("\"crowd\"") && error.contains("game.budgets.target"), "{error}");
    let error = bundle::check_records("crowd", 0, MAX_KEYS + 1, false).unwrap_err().to_string();
    assert!(
        error.contains(&format!("{} keys", MAX_KEYS + 1))
            && error.contains("game.budgets.target"),
        "{error}"
    );
}

#[test]
fn animation_above_the_portable_key_limit_is_read_only_as_long_as_the_file() {
    let mut a = convert("shape.glb", &glb(expressive_panel()), &Value::Null).unwrap();
    a.imported.stream.keys.resize(MAX_KEYS + 1, Key { time: 0., value: [0.; 4] });
    let bytes = a.encode().unwrap();
    assert_eq!(Package::read(&bytes).unwrap().imported.stream.keys.len(), MAX_KEYS + 1);
    let mut stream = vec![];
    a.imported.stream.write(&mut stream);
    assert!(Stream::read(&stream).is_err());
    // A file that only claims its keys is refused before any are made.
    stream.truncate(4096);
    assert_eq!(Stream::read_for(&stream, true).unwrap_err(), "truncated model stream");
}
