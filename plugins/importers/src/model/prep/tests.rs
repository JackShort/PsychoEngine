use super::*;
use std::{fs, path::PathBuf};
#[path = "character/tests.rs"]
mod characters;
#[path = "replace/tests.rs"]
mod replacement_sources;
#[path = "lod/tests.rs"]
mod lod_planning;
#[path = "refinement_tests.rs"]
mod refinement_policy;
#[path = "weight_copy_tests.rs"]
mod weight_copies;

struct Workspace(PathBuf);
impl Workspace {
    fn new() -> Self {
        crate::register_host();
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "engine-preparation-test-{}-{serial}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn block(size: [f32; 3], at: [f32; 3]) -> Value {
    json!({"kind":"box","size":size,"translation":at,"bevel":0.02})
}
fn biped() -> Value {
    let mut parts = vec![
        block([0.42, 0.68, 0.28], [0., 1.19, 0.]),
        block([0.32, 0.42, 0.29], [0., 1.68, 0.]),
    ];
    for side in [-1., 1.] {
        parts.push(block([0.17, 0.95, 0.18], [side * 0.136, 0.475, 0.]));
        parts.push(block([0.78, 0.15, 0.17], [side * 0.55, 1.45, 0.]));
    }
    json!({"parts":parts})
}
fn quadruped() -> Value {
    let mut parts = vec![
        block([0.56, 0.5, 1.24], [0., 0.68, 0.]),
        block([0.3, 0.4, 0.42], [0., 0.99, 0.68]),
    ];
    for x in [-0.21, 0.21] {
        for z in [-0.43, 0.43] {
            parts.push(block([0.12, 0.6, 0.12], [x, 0.3, z]));
        }
    }
    json!({"parts":parts})
}
fn args(name: &str, v: Value, settings: Value) -> Value {
    json!({"id":name,"geometry":v,"settings":settings,"author":"Test","license":"Test fixture","distribute":true})
}

#[test]
fn discovery_example_is_executable_and_names_the_model_fields() {
    let mut schema = json!({
        "type": "object",
        "properties": {
            "base": {"type": "string"},
            "id": {"type": "string"},
            "source": {"type": "string"},
            "geometry": {"type": "object"},
            "derivedFrom": {"type": "array"},
            "author": {"type": "string"},
            "license": {"type": "string"},
            "distribute": {"type": "boolean"},
            "settings": {"type": "object"}
        }
    });
    guide::schema("models.prepare", &mut schema);
    assert!(
        schema["properties"]["settings"]["properties"]["rig"]["description"].is_string()
    );
    let mut example = json!({"base": "r_1", "id": "hero", "requestKey": "k1", "session": "s_1"});
    guide::example("models.prepare", &mut example);
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    let result = prepare(&root.0, &mut p, &example).unwrap();
    assert_eq!(result["id"], "marker");
    assert_eq!(result["report"]["joints"], 5);
    assert_eq!(result["report"]["clips"][0]["name"], "rig-check");
}

#[test]
fn clip_selection_repacks_cubic_keys_and_drops_retired_markers() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    let authored = json!({"name":"compress","channels":[{"node":"joint_1","path":"scale","curve":"cubic","times":[0,1],"values":[
        [0,0,0],[1,1,1],[0,0,0],[0,0,0],[1,0.7,1],[0,0,0]
    ]}]});
    let settings = json!({"rig":{"type":"chain","segments":4},"animations":[authored],
        "markers":{"compress":[{"name":"soft","time":0.5}]}});
    prepare(
        &root.0,
        &mut p,
        &args(
            "base",
            json!({"kind":"capsule","size":[0.45,2,0.45]}),
            settings,
        ),
    )
    .unwrap();
    let result = prepare(
        &root.0,
        &mut p,
        &json!({"id":"trimmed","source":"base","settings":{"clips":["compress"]}}),
    )
    .unwrap();
    assert_eq!(result["report"]["clips"].as_array().unwrap().len(), 1);
    assert_eq!(
        result["report"]["clips"][0]["markers"],
        p.assets["trimmed"].settings["motion"]["compress"]["markers"],
    );
    let clip = load(&root.0, &p.assets["trimmed"]).unwrap().imported;
    assert_eq!(clip.stream.keys.len(), 6);
    assert_eq!(clip.model.rig.clips[0].channels[0].first, 0);
    assert_eq!(
        p.assets["trimmed"].settings["motion"]["compress"]["markers"][0]["name"],
        "soft"
    );
    let reset =
        json!({"id":"reset","source":"base","settings":{"clips":[],"animations":[authored]}});
    prepare(&root.0, &mut p, &reset).unwrap();
    assert!(
        p.assets["reset"].settings["motion"]["compress"]
            .get("markers")
            .is_none()
    );
    let invalid = json!({"id":"bad","source":"base","settings":{"clips":["missing"]}});
    assert!(prepare(&root.0, &mut p, &invalid).is_err());
    assert!(!p.assets.contains_key("bad"));
}

#[test]
fn automatic_fits_generated_weights_and_pose_inspection() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    for (id, v, kind, n) in [
        ("biped", biped(), "humanoid", 17),
        ("animal", quadruped(), "quadruped", 18),
    ] {
        let result = prepare(
            &root.0,
            &mut p,
            &args(id, v, json!({"rig":"auto","coarseTriangles":150})),
        )
        .unwrap();
        let metrics = &result["report"]["preparation"];
        let guide = &metrics["rigging"];
        assert_eq!(guide["type"], kind);
        assert_eq!(guide["bones"].as_array().unwrap().len(), n);
        assert_eq!(guide["weights"]["unweighted"], 0);
        assert!(
            metrics["variants"]["fine"]["bind"]["silhouetteError"]
                .as_f64()
                .unwrap()
                < 0.001
        );
        assert_eq!(
            metrics["variants"]["coarse"]["deformation"]["available"],
            true
        );
        let pose = inspect(
            &root.0,
            &p,
            "rev1",
            "models.pose",
            &json!({"id":id,"clip":"rig-check","seconds":0.75,"table":"bones","limit":2}),
        )
        .unwrap();
        assert_eq!(pose["total"], n);
        assert_eq!(pose["rows"].as_array().unwrap().len(), 2);
        let next=inspect(&root.0,&p,"rev1","models.pose",&json!({"id":id,"clip":"rig-check","seconds":0.75,"table":"bones","cursor":pose["cursor"],"limit":4})).unwrap();
        assert_eq!(next["rows"][0]["joint"], 2);
        assert!(inspect(&root.0,&p,"rev2","models.pose",&json!({"id":id,"clip":"rig-check","seconds":0.75,"table":"bones","cursor":pose["cursor"]})).is_err());
        let weights = inspect(
            &root.0,
            &p,
            "rev1",
            "models.inspect",
            &json!({"id":id,"table":"weights","piece":0}),
        )
        .unwrap();
        let face = inspect(
            &root.0,
            &p,
            "rev1",
            "models.pose",
            &json!({"id":id,"clip":"rig-check","seconds":0.75,"table":"triangles","limit":1}),
        )
        .unwrap();
        let tri = &face["rows"][0];
        assert_eq!(face["lod"], "fine");
        assert_eq!(tri["vertices"].as_array().unwrap().len(), 3);
        assert!(tri["area"].as_f64().unwrap() > 0.);
        assert_eq!(tri["positions"].as_array().unwrap().len(), 3);
        for v in weights["rows"].as_array().unwrap() {
            let list = v["influences"].as_array().unwrap();
            assert!((1..=4).contains(&list.len()));
            assert!(
                (list
                    .iter()
                    .map(|e| e["weight"].as_f64().unwrap())
                    .sum::<f64>()
                    - 1.)
                    .abs()
                    < 1e-5
            );
        }
        let compiled = load(&root.0, &p.assets[id]).unwrap();
        let mut rest = Pose::default();
        let mut bent = Pose::default();
        let rig = &compiled.imported.model.rig;
        let g = &compiled.imported.stream;
        rig.sample(&g.keys, None, 0., false, &mut rest);
        rig.sample(&g.keys, Some(0), 0.75, false, &mut bent);
        assert!(
            rest.joints
                .iter()
                .all(|m| m.abs_diff_eq(Mat4::IDENTITY, 1e-4))
        );
        assert!(
            bent.joints
                .iter()
                .any(|m| !m.abs_diff_eq(Mat4::IDENTITY, 1e-4))
        );
    }
}

#[test]
fn unsupported_anatomy_preserves_original_and_custom_guide_inherits_rights() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    let mut a = args(
        "tube",
        json!({"kind":"capsule","size":[0.4,1.8,0.4]}),
        json!({}),
    );
    a["distribute"] = json!(false);
    prepare(&root.0, &mut p, &a).unwrap();
    let first = p.assets["tube"].clone();
    let err = prepare(
        &root.0,
        &mut p,
        &json!({"source":"tube","id":"bad","settings":{"rig":"auto"}}),
    )
    .unwrap_err();
    assert_eq!(
        engine::error::message("models.prepare", &err)["code"],
        "unsupported_anatomy"
    );
    assert!(!p.assets.contains_key("bad"));
    let custom = json!({"type":"custom","joints":[
        {"name":"base","position":[0,-0.9,0]},
        {"name":"elbow","parent":"base","position":[0,0,0],"tip":[0,0.9,0]}
    ]});
    let result = prepare(
        &root.0,
        &mut p,
        &json!({"source":"tube","id":"custom","distribute":true,"settings":{"rig":custom}}),
    )
    .unwrap();
    assert_eq!(result["report"]["joints"], 2);
    assert_eq!(result["distribute"], false);
    assert_eq!(first, p.assets["tube"]);
    assert_ne!(p.assets["custom"].digest, p.assets["tube"].digest);
    let mut overlay = p.clone();
    let a = json!({"source":"tube","id":"chain","dryRun":true,"settings":{"rig":{"type":"chain","segments":5}}});
    let result = prepare(&root.0, &mut overlay, &a).unwrap();
    assert_eq!(result["report"]["joints"], 5);
    assert!(
        !root
            .0
            .join(".engine/blobs")
            .join(result.text("digest").unwrap())
            .exists()
    );
}

#[test]
fn retarget_keeps_bone_lengths_maps_world_rotations_and_scales_root_translation() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    let arm = |h: f32| json!({"kind":"capsule","size":[0.3,h,0.3],"translation":[0,h*0.5,0]});
    let mut a = args(
        "controlled",
        arm(2.),
        json!({
            "rig":{"type":"custom","testPose":false,"joints":[
                {"name":"base","position":[0,0,0]},
                {"name":"hinge","parent":"base","position":[0,1,0],"tip":[0,2,0]}
            ]},
            "animations":[{"name":"open","channels":[
                {"node":"base","path":"translation","times":[0,1],"values":[[0,0,0],[1,0,0]]},
                {"node":"hinge","path":"rotation","times":[0,1],"values":[[0,0,0,1],[0,0,1,1]]}
            ]}],
            "markers":{"open":[{"name":"click","time":0.5}]}
        }),
    );
    a["distribute"] = json!(false);
    prepare(&root.0, &mut p, &a).unwrap();
    let mut next = args(
        "large",
        arm(4.),
        json!({
            "rig":{"type":"custom","testPose":false,"joints":[
                {"name":"mount","position":[0,0,0]},
                {"name":"bend","parent":"mount","position":[0,2,0],"tip":[0,4,0]}
            ]},
            "retarget":{"source":"controlled","prefix":"t-","strict":true,"root":"base"}
        }),
    );
    let unsupported = prepare(&root.0, &mut p, &next).unwrap_err();
    assert_eq!(
        engine::error::message("models.prepare", &unsupported)["code"],
        "incompatible_rig"
    );
    next["settings"]["retarget"]["map"] = json!({"base":"mount","hinge":"bend"});
    let result = prepare(&root.0, &mut p, &next).unwrap();
    assert_eq!(result["distribute"], false);
    assert_eq!(result["report"]["preparation"]["retarget"]["scale"], 2.);
    assert_eq!(result["report"]["clips"][0]["markers"][0]["name"], "click");
    assert_eq!(
        p.assets["large"].settings["motion"]["t-open"]["markers"][0]["name"],
        "click"
    );
    let package = load(&root.0, &p.assets["large"]).unwrap();
    let g = &package.imported;
    let mut pose = Pose::default();
    g.model
        .rig
        .sample(&g.stream.keys, Some(0), 0.5, false, &mut pose);
    assert!(pose.world[0].w_axis.truncate().abs_diff_eq(Vec3::X, 1e-5));
    assert!(
        pose.world[1]
            .w_axis
            .truncate()
            .abs_diff_eq(Vec3::new(1., 2., 0.), 1e-5)
    );
    assert!(
        pose.world[1]
            .transform_vector3(Vec3::Y)
            .abs_diff_eq(Vec3::new(-1., 1., 0.).normalize(), 1e-5)
    );
}

#[test]
fn constrained_rebuild_handles_splits_weld_duplicate_and_winding() {
    let mut source = Source::default();
    let vertex = |x: f32, y: f32| ModelVertex::new(Vec3::new(x, y, 0.), Vec3::X, Vec2::new(x, y));
    let mut vertex_b = vertex(2., 0.);
    vertex_b.joints[0] = 1;
    let mut vertex_c = vertex(0., 1.);
    vertex_c.joints[0] = 2;
    source
        .add(RawPiece {
            vertices: vec![vertex(0., 0.), vertex_b, vertex_c, vertex(0., 0.)],
            indices: vec![0, 1, 2, 2, 3, 1, 1, 1, 3],
            ..Default::default()
        })
        .unwrap();
    let result = topology::rebuild(&mut source, &json!({"normals":true})).unwrap();
    assert_eq!(result["weldedVertices"], 1);
    assert_eq!(result["removedDuplicate"], 1);
    assert_eq!(result["removedDegenerate"], 1);
    assert!(
        source.pieces[0]
            .vertices
            .iter()
            .all(|v| v.normal == [0, 0, 127, 0])
    );
    for (limit, target) in [(2.4, 1), (2.1, 2), (1.5, 3), (0.4, 4)] {
        let mut copy = Source::default();
        let p = &source.pieces[0];
        copy.add(RawPiece {
            vertices: p.vertices.clone(),
            indices: p.indices.clone(),
            ..Default::default()
        })
        .unwrap();
        let result = topology::rebuild(
            &mut copy,
            &json!({"mode":"rebuild","maxEdge":limit,"flips":false}),
        )
        .unwrap();
        assert_eq!(result["rebuiltTriangles"], target);
        let p = &copy.pieces[0];
        let mut area = 0.;
        for tri in p.indices.chunks_exact(3) {
            let [a, b, c] =
                [tri[0], tri[1], tri[2]].map(|i| Vec3::from_array(p.vertices[i as usize].pos));
            let twice = (b - a).cross(c - a).z;
            assert!(twice > 0.);
            area += twice * 0.5;
        }
        assert_eq!(area, 1.);
        assert!(
            p.vertices
                .iter()
                .all(|v| v.weights.iter().map(|&x| x as u16).sum::<u16>() == 255)
        );
    }
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    let a = args(
        "cuboid",
        json!({"kind":"box"}),
        json!({"topology":{"mode":"rebuild","relax":0.1}}),
    );
    let result = prepare(&root.0, &mut p, &a).unwrap();
    let details = &result["report"]["preparation"];
    assert_eq!(details["topology"]["repairedTriangles"], 12);
    assert_eq!(details["topology"]["rebuiltTriangles"], 48);
    assert!(
        details["variants"]["fine"]["bind"]["silhouetteError"]
            .as_f64()
            .unwrap()
            < 0.005
    );
    assert!(
        details["variants"]["fine"]["bind"]["materialContinuity"]
            .as_f64()
            .unwrap()
            > 0.999
    );
}

#[test]
fn padded_atlas_preserves_skin_and_bakes_materials_at_all_levels() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    let geometry = json!({"parts":[
        {"kind":"box","translation":[-0.55,0,0],"color":"#d09552","roughness":0.2,"metallic":0.9},
        {"kind":"box","translation":[ 0.55,0,0],"color":"#205090","roughness":0.7,"metallic":0.1}
    ]});
    let a = args(
        "painted",
        geometry,
        json!({"rig":{"type":"chain","segments":3},
        "uv":{"mode":"atlas","padding":4,"bake":true},"triangles":120,"coarseTriangles":22}),
    );
    let result = prepare(&root.0, &mut p, &a).unwrap();
    let info = &result["report"]["preparation"];
    let uv = &info["uv"];
    assert_eq!(uv["baking"]["outputLayers"], 1);
    assert_eq!(uv["baking"]["subpixelCharts"], 0);
    assert_eq!(uv["charts"], 12);
    assert_eq!(uv["padding"], 4);
    assert!(uv["coverage"].as_f64().unwrap() > 0.5);
    let stats = &info["variants"]["fine"];
    assert!(stats["bind"]["silhouetteError"].as_f64().unwrap() < 0.001);
    assert!(stats["deformation"]["silhouetteError"].as_f64().unwrap() < 0.001);
    assert!(
        stats["bind"]["materialContinuity"].as_f64().unwrap() > 0.975,
        "{stats}"
    );
    let pack = load(&root.0, &p.assets["painted"]).unwrap();
    let data = &pack.imported;
    for edge in material::EDGES {
        let maps = pixels::Maps::read(&pack.maps, edge).unwrap();
        for i in 0..data.model.pieces.len() {
            let (g, indices) = geometry_of(data, i);
            for t in indices.chunks_exact(3) {
                let uv = [t[0], t[1], t[2]].map(|j| Vec2::from_array(g.vertices[j as usize].uv));
                assert!(
                    uv.iter()
                        .all(|v| v.min_element() >= 4. / 512. && v.max_element() <= 1. - 4. / 512.)
                );
                let (color, response) = maps.sample(Some(0), uv.into_iter().sum::<Vec2>() / 3.);
                let expected_metal = if i == 0 { 230 } else { 26 };
                assert!(color[3] == 255 && response[3].abs_diff(expected_metal) <= 2);
                if i == 0 {
                    assert!(color[0] > color[2] && response[2] < 65);
                } else {
                    assert!(color[2] > color[0] && response[2] > 155);
                }
            }
        }
    }
    fn geometry_of(data: &Imported, i: usize) -> (&Stream, &[u32]) {
        super::geometry(data, true, i)
    }
}

#[test]
fn imported_chart_inspection_detects_overlap_and_validates_new_layout() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    prepare(
        &root.0,
        &mut p,
        &args("source", json!({"kind":"box"}), json!({})),
    )
    .unwrap();
    let query = |p: &Project, id: &str, table: &str| {
        inspect(
            &root.0,
            p,
            "revision",
            "models.inspect",
            &json!({"id":id,"table":table}),
        )
        .unwrap()
    };
    let original = query(&p, "source", "overlaps");
    assert!(original["uv"]["overlapPairs"].as_u64().unwrap() >= 6);
    assert!(original["total"].as_u64().unwrap() >= 6);
    assert_eq!(original["uv"]["coverage"], Value::Null);
    let mut previous = None;
    for name in ["layout-a", "layout-b"] {
        let result = prepare(
            &root.0,
            &mut p,
            &json!({"id":name,"source":"source","settings":{"uv":{"mode":"box","padding":5}}}),
        )
        .unwrap();
        let uv = &result["report"]["preparation"]["uv"];
        assert_eq!(uv["charts"], 6);
        assert_eq!(uv["fine"]["charts"], 6);
        assert_eq!(uv["fine"]["overlapPairs"], 0);
        assert_eq!(uv["fine"]["overlapComplete"], true);
        assert_eq!(uv["fine"]["degenerateUv"], 0);
        assert_eq!(uv["fine"]["seams"], 12);
        assert_eq!(uv["fine"]["boundaries"], 0);
        assert!(uv["fine"]["safePaddingPixels"].as_f64().unwrap() >= 5.);
        let coverage = uv["fine"]["coverage"].as_f64().unwrap();
        assert!((0.55..0.67).contains(&coverage));
        assert!((coverage - uv["coverage"].as_f64().unwrap()).abs() < 1e-4);
        assert!(uv["fine"]["texelsPerMetre"].as_f64().unwrap() > 140.);
        let charts = query(&p, name, "charts");
        assert_eq!(charts["total"], 6);
        assert!(
            charts["rows"]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["triangles"] == 2 && row["chartCoverage"].as_f64().unwrap() > 0.999)
        );
        let seams = query(&p, name, "seams");
        assert_eq!(seams["total"], 12);
        assert!(
            seams["rows"]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["kind"] == "split")
        );
        if let Some(prior) = previous {
            assert_eq!(result["digest"], prior);
        }
        previous = Some(result["digest"].clone());
    }
}

#[test]
fn curved_mesh_uv_split_and_failure_reporting() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    let a = args(
        "arch",
        json!({"kind":"torus","segments":48,"tube":0.15}),
        json!({
            "uv":{"padding":2,"maxAngle":77},"triangles":1800,"coarseTriangles":420
        }),
    );
    let result = prepare(&root.0, &mut p, &a).unwrap();
    let uv = &result["report"]["preparation"]["uv"];
    let fine = &uv["fine"];
    assert!(fine["charts"].as_u64().unwrap() > 4);
    assert_eq!(fine["overlapPairs"], 0, "{uv}");
    assert_eq!(fine["degenerateUv"], 0);
    assert!(fine["safePaddingPixels"].as_f64().unwrap() >= 1.9);
    let a = args(
        "overflow",
        json!({"parts":(0..50).map(|i|json!({"kind":"box","translation":[i,0,0]})).collect::<Vec<_>>()}),
        json!({"uv":{"padding":16}}),
    );
    let err = prepare(&root.0, &mut p, &a).unwrap_err();
    assert_eq!(
        engine::error::message("models.prepare", &err)["code"],
        "atlas_full"
    );
    assert!(!p.assets.contains_key("overflow"));
}

#[test]
fn nested_credits_retain_each_listing_and_local_author_after_source_removal() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    let base = args("base", json!({"kind":"box"}), json!({}));
    prepare(&root.0, &mut p, &base).unwrap();
    let mut inputs = Inputs::default();
    inputs.read(&p, "base").unwrap();
    for (key, license) in [("surface", "CC BY 4.0"), ("clip", "Fab Standard")] {
        let mut record = p.assets["base"].clone();
        record.settings = json!({"provenance":{"provider":"Fab","uid":key,"title":key,
            "seller":format!("maker-{key}"),"licenseUrl":format!("https://example.org/{key}/license"),"digest":key}});
        record.license = license.to_string();
        p.assets.insert(key.to_string(), record);
        inputs.read(&p, key).unwrap();
    }
    let mut derived = p.assets["base"].clone();
    let mut settings = json!({});
    (derived.author, derived.license, derived.distribute) =
        inputs.record(&p, &mut settings).unwrap();
    derived.settings = settings;
    p.assets.clear();
    p.assets.insert("combined".into(), derived);
    prepare(
        &root.0,
        &mut p,
        &json!({"id":"resident","source":"combined","settings":{"topology":"repair"}}),
    )
    .unwrap();
    p.assets.remove("combined");
    p.scene.entities.push(
        serde_json::from_value(json!({"id":"root","name":"Scene model","components":{
        "Visual":{"kind":"model","asset":"resident"}}}))
        .unwrap(),
    );
    let list = engine::provenance::credits(&p);
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["license"], "Fab Standard");
    assert_eq!(list[1]["license"], "CC BY 4.0");
    assert!(
        list.iter()
            .all(|v| v["assets"].as_array().unwrap().len() == 1
                && v["assets"][0]["id"] == "resident")
    );
    let text = engine::provenance::credit_text(&p);
    assert!(text.contains("Test · Test fixture"));
    assert!(text.contains("maker-clip · Fab Standard"));
    assert!(text.contains("maker-surface · CC BY 4.0"));
    assert_eq!(
        text.matches("https://example.org/surface/license").count(),
        1
    );
}

fn actor(p: &mut Project, asset: &str) {
    let mut owner = world::Components::default();
    owner.body = Some(world::Body::default());
    owner.driver = Some(world::Driver::default());
    let mut e: world::Entity =
        serde_json::from_value(json!({"id":"actor","name":"Owner","components":{}})).unwrap();
    e.components = owner;
    p.scene.entities.push(e);
    p.scene.entities.push(
        serde_json::from_value(json!({"id":"skin","name":"Visual","parent":"actor",
        "components":{"Visual":{"kind":"model","asset":asset}}}))
        .unwrap(),
    );
}
fn paint(root: &DiskPath, p: &mut Project, id: &str, slot: u32, color: [u8; 4], flags: u32) {
    let image = image::RgbaImage::from_pixel(4, 4, image::Rgba(color));
    let maps = surfaces::Maps {
        color: Some(image),
        ..Default::default()
    };
    let bytes = maps.encode(slot, flags, &json!({})).unwrap();
    let digest = world::digest(&bytes);
    let record = Asset {
        format: "surface".into(),
        digest: digest.clone(),
        source: assets::source_name(&digest, "surface"),
        bytes: bytes.len(),
        license: "Test license".into(),
        author: "Artist".into(),
        distribute: true,
        settings: json!({"slot":slot,"flags":flags}),
    };
    assets::persist(root, &digest, &bytes).unwrap();
    p.assets.insert(id.into(), record);
}
#[test]
fn a_replacement_finds_the_collider_any_number_of_levels_above() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    for (key, size) in [("live", 1.), ("big", 1.8)] {
        let a = args(key, json!({"kind":"box","color":"#bb3613","size":[1.,size,1.]}), json!({}));
        prepare(&root.0, &mut p, &a).unwrap();
    }
    actor(&mut p, "live");
    for n in [40, 4096] {
        let mut p = p.clone();
        let mut above = String::from("actor");
        for i in 0..n {
            let id = format!("n{i}");
            p.scene.entities.push(serde_json::from_value(json!({"id":id,"name":"Link","parent":above,"components":{}})).unwrap());
            above = id;
        }
        p.scene.entities.iter_mut().find(|e| e.id == "skin").unwrap().parent = Some(above);
        let result = compatibility(&root.0, &p, "first", &json!({"id":"live","replacement":"big"})).unwrap();
        assert_eq!(result["issues"][0]["code"], "collider_fit");
        assert_eq!(result["issues"][0]["colliders"][0], "actor");
    }
}
#[test]
fn replacement_keeps_ids_colliders_and_donor_intact() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    for (key, kind, color, size) in [
        ("live", "box", "#bb3613", 1.),
        ("mesh", "sphere", "#0091ac", 1.),
        ("big", "box", "#fff000", 1.8),
    ] {
        let a = args(
            key,
            json!({"kind":kind,"color":color,"size":[1.,size,1.]}),
            json!({}),
        );
        prepare(&root.0, &mut p, &a).unwrap();
    }
    actor(&mut p, "live");
    let original = p.clone();
    let simulation = p.simulation_id();
    let mut request = json!({"id":"live","replacement":"big"});
    let result = compatibility(&root.0, &p, "first", &request).unwrap();
    assert_eq!(result["compatible"], false);
    assert_eq!(result["issues"][0]["code"], "collider_fit");
    assert_eq!(result["issues"][0]["colliders"][0], "actor");
    assert!(replace(&root.0, &mut p, &request).is_err());
    assert_eq!(p, original);
    request["keepCollider"] = json!(true);
    let review = compatibility(&root.0, &p, "first", &request).unwrap();
    assert_eq!(review["compatible"], true);
    assert_eq!(review["warnings"][0]["code"], "collider_fit");
    let paint = json!({"id":"live","replacement":"mesh","mode":"materials"});
    replace(&root.0, &mut p, &paint).unwrap();
    let load_one = |a: &Asset| load(&root.0, a).unwrap().imported;
    let current = load_one(&p.assets["live"]);
    let old = load_one(&original.assets["live"]);
    let donor = load_one(&original.assets["mesh"]);
    assert_eq!(
        current.model.pieces[0].material,
        donor.model.pieces[0].material
    );
    assert_eq!(&current.stream.indices, &old.stream.indices);
    assert_ne!(&current.stream.indices, &donor.stream.indices);
    p = original.clone();
    let patch = json!({"id":"live","replacement":"mesh","mode":"mesh"});
    let expected = compatibility(&root.0, &p, "first", &patch).unwrap();
    let result = replace(&root.0, &mut p, &patch).unwrap();
    assert_eq!(result["nextDigest"], expected["nextDigest"]);
    assert_eq!(result["nextDigest"], p.assets["live"].digest);
    let current = load_one(&p.assets["live"]);
    assert_eq!(
        current.model.pieces[0].material,
        old.model.pieces[0].material
    );
    assert_eq!(current.stream.indices, donor.stream.indices);
    assert_eq!(p.scene, original.scene);
    assert_eq!(p.simulation_id(), simulation);
    assert_eq!(p.assets["mesh"], original.assets["mesh"]);
    assert_eq!(
        assets::bytes(&root.0, &original.assets["live"])
            .unwrap()
            .len(),
        original.assets["live"].bytes
    );
}
#[test]
fn replacing_animations_preserves_rest_pose_and_rejects_incompatible_rigs() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    for (key, n, duration, z) in [
        ("live", 3, 1, 0.3),
        ("new", 3, 1, 0.8),
        ("other", 4, 1, 0.6),
        ("slow", 3, 2, 0.8),
    ] {
        let settings = json!({"rig":{"type":"chain","segments":n,"testPose":false},"animations":[
            {"name":"swing","seconds":duration,"channels":[{"node":"joint_1","path":"rotation","times":[0,1],"values":[[0,0,0,1],[0,0,z,1]]}]}
        ]});
        prepare(
            &root.0,
            &mut p,
            &args(key, json!({"kind":"capsule","size":[0.4,2,0.4]}), settings),
        )
        .unwrap();
    }
    actor(&mut p, "live");
    let old = p.clone();
    let signature = p.simulation_id();
    let mut req = json!({"id":"live","replacement":"other","mode":"animations"});
    for (key, code) in [
        ("other", "incompatible_rig"),
        ("slow", "incompatible_clips"),
    ] {
        req["replacement"] = json!(key);
        let result = compatibility(&root.0, &p, "rev", &req).unwrap();
        assert_eq!(result["issues"][0]["code"], code);
        let err = replace(&root.0, &mut p, &req).unwrap_err();
        assert_eq!(
            engine::error::message("models.replace", &err)["code"],
            "incompatible_replacement"
        );
        assert_eq!(p, old);
    }
    let pose = |p: &Project, id: &str, t: f32| {
        inspect(
            &root.0,
            p,
            "rev",
            "models.pose",
            &json!({"id":id,"table":"bones","clip":"swing","seconds":t}),
        )
        .unwrap()["rows"]
            .clone()
    };
    req["replacement"] = json!("new");
    replace(&root.0, &mut p, &req).unwrap();
    assert_eq!(pose(&p, "live", 0.), pose(&old, "live", 0.));
    assert_ne!(pose(&p, "live", 1.), pose(&old, "live", 1.));
    assert_eq!(pose(&p, "live", 1.), pose(&p, "new", 1.));
    assert_eq!(p.simulation_id(), signature);
}

#[test]
fn live_preflight_tracks_fitted_colliders_and_retains_original_credits() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    for (id, kind) in [("live", "box"), ("other", "sphere")] {
        prepare(&root.0, &mut p, &args(id, json!({"kind":kind}), json!({}))).unwrap();
    }
    actor(&mut p, "live");
    let asset = p.assets.get_mut("live").unwrap();
    asset.settings["provenance"] = json!({"uid":"old-model","provider":"Fab","title":"Sample",
        "seller":"First author","digest":"previous","url":"https://example.org/model"});
    asset.license = "CC BY 4.0".into();
    let fit = json!({"kind":"collision","version":1,"info":{
        "digest":"collider","shapeCount":1,"source":{"type":"asset","asset":"live","assets":[{
            "id":"live","digest":asset.digest,"format":asset.format,"author":asset.author,"license":asset.license,
            "distribute":true,"credits":engine::provenance::collision_credits(asset)
        }]}
    }});
    p.scene.recipes.insert("geometry.output.shell".into(), fit);
    assert_eq!(engine::assets::stale_collision_fits(&p), json!([]));
    let old = p.clone();
    let mut request = json!({"id":"live","replacement":"other"});
    let review = compatibility(&root.0, &p, "rev1", &request).unwrap();
    assert_eq!(review["issues"][0]["code"], "stale_collision_fit");
    assert_eq!(review["issues"][0]["id"], "shell");
    request["keepCollider"] = json!(true);
    replace(&root.0, &mut p, &request).unwrap();
    let rejected = live::compare(&root.0, &old, &p, false).unwrap();
    assert_eq!(rejected["compatible"], false);
    assert_eq!(rejected["issues"][0]["code"], "stale_collision_fit");
    let accepted = live::compare(&root.0, &old, &p, true).unwrap();
    assert_eq!(accepted["compatible"], true);
    assert_eq!(accepted["warnings"][0]["code"], "stale_collision_fit");
    let credits = engine::provenance::credits(&p);
    assert_eq!(credits.len(), 1);
    assert_eq!(credits[0]["assets"][0]["format"], "collision");
    assert!(engine::provenance::credit_text(&p).contains("First author · CC BY 4.0"));
    p.scene
        .entities
        .iter_mut()
        .find(|e| e.id == "actor")
        .unwrap()
        .components
        .body = None;
    let changed = live::compare(&root.0, &old, &p, true).unwrap();
    assert_eq!(changed["compatible"], false);
    assert!(
        changed["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["code"] == "collider_changed")
    );
}
#[test]
fn local_map_archive_assigns_private_slots_and_preserves_replacement_binding() {
    use std::io::{Cursor, Write};
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    fs::create_dir(root.0.join("assets")).unwrap();
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, rgb) in [("base.tga", [50, 80, 170]), ("packed.tga", [233, 80, 32])] {
        let mut bytes = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 24, 32];
        bytes.extend(rgb.into_iter().rev());
        archive
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        archive.write_all(&bytes).unwrap();
    }
    let raw = archive.finish().unwrap().into_inner();
    fs::write(root.0.join("assets/tiles.zip"), &raw).unwrap();
    let request = json!({"id":"tile","path":"assets/tiles.zip","author":"Tester","license":"Test grant","distribute":true,
        "settings":{"kind":"surface","maps":{"color":"base.tga","orm":"packed.tga"}}});
    let result = assets::import(&root.0, &mut p, &request).unwrap();
    assert_eq!(result["report"]["visualOnly"], true);
    assert_eq!(result["report"]["channels"]["orm"], true);
    assert_eq!(
        p.assets["tile"].settings["sourceDigest"],
        world::digest(&raw)
    );
    let tile = assets::bytes(&root.0, &p.assets["tile"]).unwrap();
    let image = material::parse(&tile).unwrap()[0].decode().unwrap();
    assert_eq!(image.slot, 0);
    assert_eq!(image.response[3], 32);
    assert!(image.response[2].abs_diff(80) < 3);
    assert!(image.color[2] > image.color[0]);
    let mut conflict = request.clone();
    conflict["id"] = json!("other");
    conflict["settings"]["slot"] = json!(0);
    assert!(assets::import(&root.0, &mut p, &conflict).is_err());
    assert!(!p.assets.contains_key("other"));
    paint(
        &root.0,
        &mut p,
        "timber",
        12,
        [130, 78, 60, 255],
        material::FABRIC,
    );
    let mut reverse = p.clone();
    let coating = json!({"id":"timber","replacement":"tile","mode":"textures"});
    replace(&root.0, &mut reverse, &coating).unwrap();
    let report = &reverse.assets["timber"].settings["report"];
    assert_eq!(report["slot"], 12);
    assert_eq!(report["flags"], material::FABRIC);
    assert_eq!(report["visualOnly"], false);
    let swap = json!({"id":"tile","replacement":"timber","mode":"materials"});
    replace(&root.0, &mut p, &swap).unwrap();
    assert_eq!(
        p.assets["tile"].settings["flags"],
        material::MODEL | material::FABRIC
    );
    assert_eq!(p.assets["tile"].settings["slot"], 0);
    assert_eq!(p.assets["timber"].settings["flags"], material::FABRIC);
}

#[test]
fn named_surface_overrides_stream_priority_base_levels_and_proxy_color() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    paint(&root.0, &mut p, "leaf", 12, [38, 169, 52, 255], 0);
    paint(&root.0, &mut p, "tile", 5, [168, 86, 24, 255], 0);
    let mut manifest = art::scene::Manifest::default();
    let output = root.0.join("bake");
    surfaces::bake(&root.0, &p, &mut manifest, &output).unwrap();
    let levels = std::fs::read(output.join("materials/coarse.mat")).unwrap();
    let layers = &manifest.materials;
    material::check_initial(layers, &levels).unwrap();
    let tiles = material::parse(&levels).unwrap();
    let leaf = tiles.iter().find(|t| t.slot == 12).unwrap();
    let tile = tiles.iter().find(|t| t.slot == 5).unwrap();
    assert_eq!((leaf.edge, tile.edge), (256, 64));
    assert_eq!(material::initial_edge(12, material::MODEL), 64);
    assert_eq!(material::initial_edge(5, material::FUR), 256);
    let [r, g, b] = layers[1].average.unwrap();
    assert!(g > r && g > b);
    assert!(material::check_initial(layers, tile.bytes).is_err());
    assert!(material::check_initial(layers, &[tile.bytes, tile.bytes].concat()).is_err());
    let full = std::fs::read(output.join("materials/12-512.mat")).unwrap();
    assert!(material::check_initial(layers, &[full.as_slice(), tile.bytes].concat()).is_err());
}

#[test]
fn texture_replacement_rebinds_all_mips_without_slot_aliasing() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    paint(
        &root.0,
        &mut p,
        "timber",
        7,
        [130, 78, 60, 255],
        material::FABRIC,
    );
    paint(&root.0, &mut p, "water", 14, [30, 92, 180, 255], 0);
    let original = p.clone();
    let request = json!({"id":"timber","replacement":"water","mode":"textures"});
    replace(&root.0, &mut p, &request).unwrap();
    assert_eq!(p.assets["water"], original.assets["water"]);
    assert_eq!(p.assets["timber"].settings["slot"], 7);
    assert_eq!(p.assets["timber"].settings["flags"], material::FABRIC);
    let bytes = assets::bytes(&root.0, &p.assets["timber"]).unwrap();
    let layers = material::parse(&bytes).unwrap();
    assert_eq!(layers.len(), 3);
    for level in layers {
        assert_eq!(level.slot, 7);
        assert_eq!(level.flags, material::FABRIC);
        let tile = level.decode().unwrap();
        assert!(tile.color[2] > tile.color[0]);
    }
    prepare(
        &root.0,
        &mut p,
        &args("base", json!({"kind":"sphere","roughness":0.4}), json!({})),
    )
    .unwrap();
    replace(
        &root.0,
        &mut p,
        &json!({"id":"base","replacement":"water","mode":"textures"}),
    )
    .unwrap();
    let package = load(&root.0, &p.assets["base"]).unwrap();
    assert_eq!(package.imported.model.pieces[0].material.roughness, 0.4);
    assert_eq!(package.imported.model.pieces[0].material.texture, Some(0));
    assert!(
        material::parse(&package.maps[0])
            .unwrap()
            .iter()
            .all(|t| t.slot == 0 && t.flags & material::MODEL != 0)
    );
    assert_eq!(
        p.assets["base"].settings["inputs"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assets::validate(&p).unwrap();
}
#[test]
fn inline_geometry_pins_immutable_sources_and_restricts_export() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    for name in ["stone", "scan"] {
        let mut input = args(name, json!({"kind":"box"}), json!({}));
        input["distribute"] = json!(name=="stone");
        prepare(&root.0, &mut p, &input).unwrap();
    }
    let mut scan = p.assets["scan"].clone();
    scan.license = "Test scan license".into();
    scan.settings = json!({"provenance":{"provider":"Fab","uid":"sample","title":"Scan",
        "seller":"Sample collection","licenseUrl":"https://example.org/sample","digest":"pin"}});
    let digest = scan.digest.clone();
    p.assets.insert("scan".into(), scan);
    let pin = json!({"id":"scan","digest":digest});
    let mut cooked = args("out",json!({"kind":"sphere"}),json!({}));
    for invalid in [
        json!(null),json!([]),json!([{"id":"absent","digest":digest}]),
        json!([{"id":"scan","digest":"0".repeat(64)}]), json!([pin,pin]),
        json!([{"id":"scan","digest":digest,"distribute":true}]),
        json!([{"id":"scan"}]),json!([{"digest":digest}]),
        json!(vec![pin.clone();65]),
    ] {
        cooked["derivedFrom"] = invalid;
        assert!(prepare(&root.0,&mut p,&cooked).is_err());
        assert!(!p.assets.contains_key("out"));
    }
    cooked["derivedFrom"] = json!([pin,{"id":"stone","digest":p.assets["stone"].digest}]);
    let result=prepare(&root.0,&mut p,&cooked).unwrap();
    assert_eq!(result["inputs"].as_array().unwrap().len(),3);
    assert_eq!(result["inputs"][1]["digest"],digest);
    assert_eq!(result["inputs"][1]["id"],"scan");
    assert_eq!(result["distribute"],false);
    p.assets.remove("scan");
    p.assets.remove("stone");
    p.scene.entities.push(serde_json::from_value(json!({"id":"exhibit","name":"Stone","components":{
        "Visual":{"kind":"model","asset":"out"}}})).unwrap());
    assert!(assets::check_rights(&p).is_err());
    let text=engine::provenance::credit_text(&p);
    assert!(text.contains("Sample collection · Test scan license"),"{text}");
    assert!(text.contains("Test · Test fixture"));
}

#[test]
fn declared_model_inputs_are_read_and_verified_before_use() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    prepare(&root.0,&mut p,&args("source",json!({"kind":"box"}),json!({}))).unwrap();
    let digest=p.assets["source"].digest.clone();
    std::fs::write(root.0.join(".engine/blobs").join(&digest),b"corrupt").unwrap();
    let mut cooked=args("out",json!({"kind":"box"}),json!({}));
    cooked["derivedFrom"]=json!([{"id":"source","digest":digest}]);
    let error=prepare(&root.0,&mut p,&cooked).unwrap_err();
    assert!(format!("{error:#}").contains("source digest mismatch"));
    assert!(!p.assets.contains_key("out"));
}
#[test]
fn identical_meshes_keep_distinct_credits_after_repeated_preparation() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    let mut pins = vec![];
    for name in ["blue", "green", "red"] {
        let mut input = args(name, json!({"kind":"box"}), json!({}));
        input["author"] = json!(name);
        input["distribute"] = json!(name != "red");
        let info = prepare(&root.0, &mut p, &input).unwrap();
        pins.push(json!({"id":name,"digest":info["digest"]}));
    }
    assert_eq!(pins[0]["digest"], pins[1]["digest"]);
    let mut piece = args("piece", json!({"kind":"box"}), json!({}));
    piece["derivedFrom"] = json!(&pins[..2]);
    let output = prepare(&root.0, &mut p, &piece).unwrap();
    let mut child = args("child", json!({"kind":"box"}), json!({}));
    child["derivedFrom"] = json!([{"id":"piece","digest":output["digest"]},pins[2]]);
    let info = prepare(&root.0, &mut p, &child).unwrap();
    assert_eq!(info["distribute"], false);
    p.assets.retain(|key,_| key=="child");
    p.scene.entities.push(serde_json::from_value(json!({"id":"exhibit","name":"Stone","components":{
        "Visual":{"kind":"model","asset":"child"}}})).unwrap());
    let credits = engine::provenance::credit_text(&p);
    for name in ["Test", "blue", "green", "red"] {
        assert_eq!(credits.matches(&format!(" · {name} · ")).count(), 1, "{credits}");
    }
}

#[test]
fn a_level_may_bring_maps_of_its_own() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    let geometry = json!({"parts":[{"kind":"box","color":"#d09552"},{"kind":"box","translation":[1,0,0],"color":"#205090"}]});
    prepare(&root.0, &mut p, &args("crate", geometry, json!({"uv":{"mode":"atlas","padding":4,"bake":true}}))).unwrap();
    let asset = p.assets["crate"].clone();
    let bytes = assets::bytes(&root.0, &asset).unwrap();
    let plain = decode(&asset, &bytes).unwrap();
    let before = plain.maps.len();
    let count = plain.imported.model.pieces.len();
    assert!(before == 1 && count == 2);
    let sheet = |color: [u8; 4], glow: bool| {
        let all = |c: [u8; 4]| c.repeat(512 * 512);
        levels::Sheet { edge: 512, color: all(color), normal: all([128, 128, 255, 255]), response: all([255, 51, 204, 255]), glow: glow.then(|| (all([80, 40, 0, 255]), 2.)) }
    };
    let level = |below: f32, own: &[bool], sheet: Option<levels::Sheet>| {
        let (stream, list) = levels::finest(&plain.imported);
        let low = |(i, own): (usize, &bool)| {
            let some = &list[i][..6];
            Some(levels::Low { vertices: some.iter().map(|&v| stream.vertices[v as usize]).collect(), indices: (0..6).collect(), from: some.to_vec(), sheet: own.then_some(0), finish: None })
        };
        levels::Level { below, pieces: own.iter().enumerate().map(low).collect(), sheets: sheet.into_iter().collect() }
    };
    let made = levels::with_levels(&asset, &bytes, &[level(300., &[false; 2], None), level(80., &[true, false], Some(sheet([200, 30, 30, 255], true)))]).unwrap();
    let package = decode(&asset, &made).unwrap();
    assert_eq!(package.maps.len(), before + 2);
    let [a, b] = [0, 1].map(|i| &package.imported.model.pieces[i]);
    assert_eq!((a.level_materials.len(), b.level_materials.len()), (2, 0));
    let own = a.coarse_material();
    assert_eq!((a.material_at(1), a.material.texture), (&a.material, Some(0)));
    assert_eq!((own.texture, own.emissive_map, own.roughness, own.metallic, own.glow), (Some(1), Some(2), 1., 1., [2.; 3]));
    let (color, response) = Swatches::read(&asset, &made).unwrap().unwrap().at(own.texture.unwrap(), [0.5; 2]);
    for (got, want) in color.iter().chain(&response).zip([200, 30, 30, 255, 128, 128, 51, 204]) {
        assert!(got.abs_diff(want) <= 3, "{color:?} {response:?}");
    }
    // The level alone wears its maps and brings no others.
    let alone = decode(&asset, &levels::only(&asset, &made, 2).unwrap()).unwrap();
    assert_eq!((alone.imported.model.pieces[0].material.texture, alone.maps.len()), (Some(1), 3));
    assert_eq!(alone.imported.model.pieces[1].material.texture, Some(0));
    let fine = decode(&asset, &levels::only(&asset, &made, 0).unwrap()).unwrap();
    assert_eq!(fine.maps, plain.maps);
    // New levels take the place of the old ones, and so do their maps.
    let again = levels::with_levels(&asset, &made, &[level(50., &[true; 2], Some(sheet([9, 9, 200, 255], false)))]).unwrap();
    let package = decode(&asset, &again).unwrap();
    assert_eq!(package.maps.len(), before + 1);
    assert!(package.imported.model.pieces.iter().all(|p| p.level_materials.len() == 1 && p.coarse_material().texture == Some(1)));
    let none = levels::with_levels(&asset, &again, &[level(50., &[false; 2], None)]).unwrap();
    assert_eq!(decode(&asset, &none).unwrap().maps, plain.maps);
    // A model of one level can change all that it wears.
    let whole = levels::only(&asset, &bytes, 0).unwrap();
    let worn = decode(&asset, &levels::worn(&asset, &whole, &level(1., &[true, false], Some(sheet([9, 200, 9, 255], false)))).unwrap()).unwrap();
    let pieces = &worn.imported.model.pieces;
    assert_eq!((pieces[0].count, pieces[0].material.texture, pieces[1].material.texture, worn.maps.len()), (6, Some(1), Some(0), 2));
    let all = levels::worn(&asset, &whole, &level(1., &[true, true], Some(sheet([9, 200, 9, 255], false)))).unwrap();
    assert_eq!(decode(&asset, &all).unwrap().maps.len(), 1);
    let mut painted = level(1., &[false, false], None);
    painted.pieces[1].as_mut().unwrap().finish = Some(Finish { roughness: 0.3, ..Finish::default() });
    let painted = decode(&asset, &levels::worn(&asset, &whole, &painted).unwrap()).unwrap();
    let [a, b] = [0, 1].map(|i| &painted.imported.model.pieces[i].material);
    assert_eq!((a.texture, b.texture, b.roughness), (Some(0), None, 0.3));
}
