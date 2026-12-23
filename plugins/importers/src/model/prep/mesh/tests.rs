use super::*;

#[test]
fn catalog_preserves_identity_across_key_and_vertex_relocation() {
    let mut project = world::fixtures::example();
    project.scene.entities = serde_json::from_value(json!([
        {"id":"a","name":"A","components":{"Visual":{"kind":"model","asset":"base"}}},
        {"id":"b","name":"B","components":{"Visual":{"kind":"model","asset":"derived"}}}
    ]))
    .unwrap();
    let mut models = BTreeMap::new();
    let mut derived = fixture();
    derived.stream.keys[1].value[0] = 0.75;
    let expected = read_asset(
        "derived",
        &asset(),
        &derived,
        "r",
        &json!({"table":"vertices"}),
    )
    .unwrap();
    for (name, mut data) in [("base", fixture()), ("derived", derived)] {
        project.assets.insert(name.into(), asset());
        data.model.source = name.into();
        data.model.pieces[0].material.texture = Some(43);
        models.insert(name.into(), data);
    }
    let mut catalog = Catalog::default();
    let mut stream = Stream::default();
    let pages = art::visual::compile(
        &project,
        &BTreeMap::new(),
        models,
        &mut catalog,
        &mut stream,
    )
    .unwrap();
    catalog.validate(&stream).unwrap();
    let source = &catalog.models[1];
    assert_ne!(source.mesh_id, catalog.models[0].mesh_id);
    assert_eq!(expected["meshId"], source.mesh_id);
    assert_eq!(source.vertex_base, 4);
    assert_eq!(source.vertex_count, 4);
    assert_eq!(source.detail_vertex_count, 4);
    assert_eq!(source.rig.clips[0].channels[0].first, 2);
    let detail = &pages[&source.detail.as_ref().unwrap().page];
    source.validate_detail(detail).unwrap();

    for row in expected["rows"].as_array().unwrap() {
        let index = row["streamIndex"].as_u64().unwrap() as usize;
        assert_eq!(row["uv"], json!(detail.vertices[index].uv));
        assert_eq!(row["uv"], json!(stream.vertices[index + 4].uv));
    }
    let m = &mut catalog.models[1];
    m.detail_vertex_count -= 1;
    assert!(m.validate_detail(detail).is_err());
    m.detail_vertex_count += 1;
    m.vertex_base = u32::MAX;
    assert!(catalog.validate(&stream).is_err());
    catalog.models[1].vertex_base = 4;
    let first = stream.indices[0];
    stream.indices[0] = 4;
    assert!(catalog.validate(&stream).is_err());
    stream.indices[0] = first;
    catalog.models[0].mesh_id = "q".repeat(64);
    assert!(catalog.validate(&stream).is_err());
    // Old catalogs lack binding metadata and still render.
    let mut old = serde_json::to_value(catalog).unwrap();
    for model in old["models"].as_array_mut().unwrap() {
        for k in [
            "mesh_id",
            "vertex_base",
            "vertex_count",
            "detail_vertex_count",
        ] {
            model.as_object_mut().unwrap().remove(k);
        }
    }
    let legacy: Catalog = serde_json::from_value(old).unwrap();
    legacy.validate(&stream).unwrap();
}

fn asset() -> Asset {
    Asset {
        digest: world::digest(b"shape"),
        source: "mesh.model".into(),
        format: "model".into(),
        license: "Original".into(),
        author: "Test".into(),
        distribute: false,
        bytes: 5,
        settings: Value::Null,
    }
}

fn fixture() -> Imported {
    let mut a = Imported::default();
    let point = |p: Vec3, uv: Vec2| {
        let mut v = ModelVertex::new(p, Vec3::Z, uv);
        v.joints = [1, 0, 0, 0];
        v.weights = [170, 85, 0, 0];
        v
    };
    let vertices = vec![
        point(Vec3::ZERO, Vec2::ZERO),
        point(Vec3::Y, Vec2::Y),
        point(Vec3::X, Vec2::X),
        point(Vec3::ZERO, Vec2::ONE),
    ];
    // A seam duplicates a position with a different UV. Both pieces also
    // share stream vertex 1. Detail and fallback walk different orders.
    a.stream.vertices = vertices.clone();
    a.detail.vertices = vertices;
    a.stream.indices = vec![2, 0, 1, 3, 1, 2];
    a.detail.indices = vec![1, 2, 3, 1, 0, 2, 1, 3, 2];
    a.stream.keys = vec![
        Key {
            time: 0.,
            value: [0.; 4],
        },
        Key {
            time: 1.,
            value: [1., 0., 0., 0.],
        },
    ];
    let m = &mut a.model;
    m.correction = Some(Mat4::from_scale(Vec3::splat(0.5)).to_cols_array());
    m.detail = Some(Detail {
        page: 0,
        threshold: 64.,
        ranges: vec![[0, 6], [6, 3]],
    });
    for i in 0..2 {
        m.pieces.push(Piece {
            first: i * 3,
            count: 3,
            node: Some(i as usize),
            skin: Some(i as usize),
            material: Finish {
                texture: Some(i + 3),
                ..Default::default()
            },
            ..Default::default()
        });
    }
    let rig = &mut m.rig;
    rig.nodes = vec![
        Node {
            name: "duplicate".into(),
            matrix: Some(Mat4::from_translation(Vec3::X * 2.).to_cols_array()),
            ..Default::default()
        },
        Node {
            name: "duplicate".into(),
            parent: Some(0),
            rest: Local {
                translation: [0., 3., 0.],
                ..Default::default()
            },
            ..Default::default()
        },
    ];
    for joints in [vec![0, 1], vec![1, 0]] {
        rig.skins.push(Skin {
            joints,
            inverse: vec![
                Mat4::IDENTITY.to_cols_array(),
                Mat4::from_translation(-Vec3::Z).to_cols_array(),
            ],
        });
    }
    rig.clips.push(Clip {
        name: "slide".into(),
        length: 1.,
        channels: vec![Channel {
            node: 1,
            path: Path::Translation,
            curve: Curve::Linear,
            first: 0,
            count: 2,
        }],
    });
    a.stream.validate().unwrap();
    a.detail.validate().unwrap();
    a.model.validate(&a.stream).unwrap();
    a.model.validate_detail(&a.detail).unwrap();
    a
}

#[test]
fn seams_piece_reuse_and_independent_lods_are_addressable() {
    let a = fixture();
    let get = |table: &str, piece: u32, lod: &str| {
        read_asset(
            "dress",
            &asset(),
            &a,
            "a",
            &json!({"table":table,"piece":piece,"lod":lod}),
        )
        .unwrap()
    };
    let summary = get("pieces", 0, "fine");
    assert_eq!(summary["rows"][0]["vertices"], 4);
    assert_eq!(summary["rows"][1]["streamFirst"], 6);
    assert_eq!(summary["rows"][1]["materialIndex"], 4);
    let v = get("vertices", 0, "fine");
    let rows = &v["rows"];
    assert_eq!(rows[2]["streamIndex"], 3);
    assert_eq!(rows[3]["streamIndex"], 0);
    assert_eq!(rows[2]["position"], rows[3]["position"]);
    assert_ne!(rows[2]["uv"], rows[3]["uv"]);
    assert_eq!(rows[0]["nodes"], json!([1, 0, 0, 0]));
    assert_eq!(rows[0]["weights"], json!([170, 85, 0, 0]));
    let p: [f32; 3] = serde_json::from_value(rows[0]["restPosition"].clone()).unwrap();
    assert!(Vec3::from_array(p).distance(Vec3::new(1., 1.5, -1. / 3.)) < 1e-6);
    assert_eq!(
        get("triangles", 0, "fine")["rows"][1]["indices"],
        json!([0, 3, 1])
    );
    for lod in ["coarse", "fine"] {
        for piece in 0..2 {
            let v = get("vertices", piece, lod);
            let t = get("triangles", piece, lod);
            assert_eq!(t["pin"], summary["pin"]);
            assert_eq!(v["stream"], lod);
            assert_eq!(v["meshId"], a.mesh_id());
            for row in t["rows"].as_array().unwrap() {
                for j in 0..3 {
                    let index = row["indices"][j].as_u64().unwrap() as usize;
                    assert_eq!(row["streamIndices"][j], v["rows"][index]["streamIndex"]);
                }
            }
        }
    }
    let j = get("joints", 0, "fine");
    let n = get("nodes", 0, "fine");
    assert_eq!(n["rows"][0]["name"], n["rows"][1]["name"]);
    assert_ne!(n["rows"][0]["poseKey"], n["rows"][1]["poseKey"]);
    assert_eq!(j["rows"][2]["node"], 1);
    assert_eq!(j["rows"][2]["skin"], 1);
    assert_eq!(j["rows"][2]["poseKey"], n["rows"][1]["poseKey"]);
}

#[test]
fn mesh_and_rig_pins_cover_their_exact_domains() {
    let mut a = fixture();
    let (id, rig) = a.mesh_ids();
    a.model.pieces[0].material.texture = Some(91);
    a.model.pieces[0].boxes.push([[-0.1; 3], [0.1; 3]]);
    a.model.detail.as_mut().unwrap().page = 193;
    assert_eq!(a.mesh_id(), id);
    a.detail.vertices[0].weights = [171, 84, 0, 0];
    assert_ne!(a.mesh_id(), id);
    assert_eq!(a.mesh_ids().1, rig);
    let mut a = fixture();
    a.stream.indices.swap(0, 1);
    assert_ne!(a.mesh_id(), id);
    let mut a = fixture();
    a.model.rig.skins[0].inverse[0][12] = 0.1;
    assert_ne!(a.mesh_ids().1, rig);
    let mut a = fixture();
    a.stream.keys[1].value[0] = 2.;
    assert_ne!(a.mesh_ids().1, rig);
    assert_ne!(a.mesh_id(), id);
}

#[test]
fn cursors_reject_mixed_revisions_pieces_and_materials() {
    let a = fixture();
    let get = |r: &str, s: &Asset, q: Value| read_asset("dress", s, &a, r, &q);
    let first = get("a", &asset(), json!({"table":"vertices","limit":1})).unwrap();
    let next = json!({"table":"vertices","limit":9,"pin":first["pin"],"cursor":first["cursor"]});
    let page = get("a", &asset(), next.clone()).unwrap();
    assert_eq!(page["start"], 1);
    assert_eq!(page["rows"].as_array().unwrap().len(), 3);
    assert_eq!(page["cursor"], Value::Null);
    assert_eq!(page["truncated"], false);
    let check = |r: &str, src: Asset, q: Value, code: &str| {
        let err = get(r, &src, q).unwrap_err();
        assert_eq!(engine::error::message("models.mesh", &err)["code"], code)
    };
    check("b", asset(), next.clone(), "cursor_expired");
    for (key, value) in [
        ("piece", json!(1)),
        ("table", json!("joints")),
        ("lod", json!("coarse")),
    ] {
        let mut q = next.clone();
        q[key] = value;
        check("a", asset(), q, "cursor_expired");
    }
    let mut swapped = asset();
    swapped.digest = world::digest(b"material");
    check("a", swapped, next, "mesh_changed");
    for invalid in [
        json!({"cursor":"bad"}),
        json!({"table":"run"}),
        json!({"lod":"mid"}),
        json!({"piece":2}),
        json!({"limit":0}),
        json!({"limit":ROW_LIMIT+1}),
    ] {
        check("a", asset(), invalid, "invalid_request")
    }
}

#[test]
fn rigid_piece_falls_back_and_rows_are_byte_bounded() {
    let mut a = fixture();
    a.model.rig = Rig::default();
    a.stream.keys.clear();
    a.model.detail = None;
    a.detail = Stream::default();
    for p in &mut a.model.pieces {
        p.node = None;
        p.skin = None;
    }
    let get =
        |table: &str| read_asset("panel", &asset(), &a, "r", &json!({"table":table})).unwrap();
    let v = get("vertices");
    assert_eq!(v["lod"], "fine");
    assert_eq!(v["stream"], "coarse");
    assert_eq!(v["rows"][0]["nodes"], Value::Null);
    for table in ["targets", "morphs", "joints", "nodes"] {
        assert_eq!(get(table)["total"], 0)
    }
    let query = Page::new("q".into(), &json!({"limit":4096})).unwrap();
    let row = "x".repeat(PAGE_BYTES / 3);
    let reply = query.rows(5, |_| Ok(json!(row))).unwrap();
    assert_eq!(reply["cursor"], "q:2");
    assert!(serde_json::to_vec(&reply["rows"]).unwrap().len() <= PAGE_BYTES);
    assert!(
        query
            .rows(1, |_| Ok(json!("x".repeat(PAGE_BYTES))))
            .is_err()
    );
}
