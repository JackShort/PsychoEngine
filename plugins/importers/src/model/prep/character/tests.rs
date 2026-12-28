use super::*;
use crate::model::pipeline::prep::character::{assemble, cast, character};

fn body(dir: &DiskPath, p: &mut Project) -> Value {
    let settings = json!({"rig":"humanoid","coarseTriangles":96,
        "markers":{"rig-check":[{"name":"wave","time":0.5}]}});
    prepare(dir, p, &args("body", biped(), settings)).unwrap()
}
fn light(dir: &DiskPath, p: &mut Project) {
    let mut v = args(
        "lamp",
        block([0.17, 0.29, 0.21], [0., -0.145, 0.]),
        json!({"coarseTriangles":18}),
    );
    v["author"] = json!("Prop artist");
    v["license"] = json!("Project only");
    v["distribute"] = json!(false);
    prepare(dir, p, &v).unwrap();
}
fn grip() -> Value {
    json!({"sockets":{"grip":{"role":"hand.R","offset":[0.05,-0.125,0.],"accepts":["lantern"]}},
        "actions":{"greet":"rig-check"},"regions":{"chest":[0],"hat":[1]}})
}
fn v3(row: &Value) -> Vec3 {
    Vec3::from_array(serde_json::from_value(row.clone()).unwrap())
}

#[test]
fn registered_commands_have_working_examples() {
    for op in ["models.character", "models.assemble", "models.cast"] {
        let mut schema = json!({
            "type": "object",
            "properties": {
                "profile": {"type": "object"},
                "parts": {"type": "object"},
                "requires": {"type": "object"},
                "table": {"type": "string"},
                "lod": {"type": "string"}
            }
        });
        super::super::guide::schema(op, &mut schema);
        let mut example = json!({});
        super::super::guide::example(op, &mut example);
        assert!(example.as_object().is_some_and(|m| !m.is_empty()), "{op} example empty");
        if op != "models.cast" {
            let spec = &schema["properties"];
            assert!(spec["profile"]["properties"]["sockets"].is_object());
            assert_eq!(spec["parts"]["maxProperties"], 256);
            let options = &spec["parts"]["additionalProperties"]["oneOf"][2]["properties"]["options"];
            assert_eq!(options["maxItems"], 512);
            let controls = &spec["profile"]["properties"]["expressions"]["additionalProperties"];
            assert_eq!(controls["maxItems"], world::visual::MAX_MORPH_CONTROLS);
        }
    }
}

#[test]
fn advertised_character_limits_work_for_ordered_choices() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    body(&root.0, &mut p);
    let mut schema = json!({"properties":{}});
    super::super::guide::schema("models.character", &mut schema);
    let parts = &schema["properties"]["parts"];
    let n = parts["maxProperties"].as_u64().unwrap() as usize;
    let choices = &parts["additionalProperties"]["oneOf"][2]["properties"]["options"];
    let max = choices["maxItems"].as_u64().unwrap() as usize;
    let absent = json!({"asset":"absent"});
    let mut slots = json!({});
    for i in 0..n {
        slots[format!("s{i}")] = json!({"optional":true, "options":[absent]});
    }
    let options = vec![absent.clone(); max - n + 1];
    slots["s0"]["options"] = json!(options);
    let mut request = json!({"id":"body", "parts":slots});
    let preview = character(&root.0, &p, "r1", &request).unwrap();
    assert_eq!(preview["compatible"], true);
    assert_eq!(preview["summary"]["choices"].as_array().unwrap().len(), n);
    request["parts"]["s0"]["options"].as_array_mut().unwrap().push(absent.clone());
    assert!(character(&root.0, &p, "r1", &request).is_err());
    request["parts"]["s0"]["options"] = json!([absent]);
    request["parts"]["extra"] = json!(absent);
    assert!(character(&root.0, &p, "r1", &request).is_err());
}

#[test]
fn measured_body_and_socket_are_in_model_metres_on_both_variants() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    body(&root.0, &mut p);
    light(&root.0, &mut p);
    let q = character(
        &root.0,
        &p,
        "r1",
        &json!({"id":"body","table":"roles","profile":grip()}),
    )
    .unwrap();
    assert_eq!(q["preview"], true);
    assert_eq!(q["summary"]["skeleton"]["nodes"], 17);
    assert_eq!(q["total"], 17);
    let m = &q["summary"]["measurements"];
    assert!((m["values"]["height"].as_f64().unwrap() - 1.89).abs() < 0.001);
    assert!(
        (m["values"]["waistWidth"].as_f64().unwrap() - 0.42).abs() < 0.01,
        "{m}"
    );
    assert!(m["values"]["waistCircumference"].as_f64().unwrap() > 1.2);
    assert!(m["values"]["armLength.L"].as_f64().unwrap() > 0.5);
    let shape: world::Shape = serde_json::from_value(m["capsule"]["shape"].clone()).unwrap();
    shape.validate().unwrap();
    prepare(
        &root.0,
        &mut p,
        &json!({"id":"small","source":"body","settings":{"fitHeight":0.945}}),
    )
    .unwrap();
    let parts = json!({"light":{"asset":"lamp","socket":"grip","kind":"lantern"}});
    let mut observed = None;
    for key in ["body", "small"] {
        let output = format!("{key}-dressed");
        assemble(
            &root.0,
            &mut p,
            &json!({"source":key,"id":output,"profile":grip(),"parts":parts}),
        )
        .unwrap();
        let a = load(&root.0, &p.assets[&output]).unwrap().imported;
        let rig = &a.model.rig;
        let mut pose = Pose::default();
        let sample = character(
            &root.0,
            &p,
            "r2",
            &json!({"id":output,"action":"greet","seconds":0.75}),
        )
        .unwrap();
        let mount = sample["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == "grip")
            .unwrap();
        let socket = rig.node_index("socket.grip").unwrap();
        assert!(v3(&mount["position"]).distance(v3(&mount["bindPosition"])) > 0.02);
        let i = sample["summary"]["parts"]["light"]["pieces"][0]
            .as_u64()
            .unwrap() as usize;
        let lamp = &a.model.pieces[i];
        assert_eq!(lamp.node, Some(socket));
        assert!(lamp.skin.is_none());
        rig.sample(
            &a.stream.keys,
            rig.clip_index("rig-check"),
            0.75,
            false,
            &mut pose,
        );
        let world = correction(&a.model) * pose.world[socket];
        assert!(world.w_axis.truncate().distance(v3(&mount["position"])) < 1e-6);
        let parent = rig.nodes[socket].parent.unwrap();
        let hand = correction(&a.model) * pose.world[parent];
        assert!(
            (world.w_axis.distance(hand.w_axis) - Vec3::new(0.05, -0.125, 0.).length()).abs()
                < 1e-6
        );
        assert!((world.x_axis.length() - 1.).abs() < 1e-6);
        let mut widths = vec![];
        for fine in [false, true] {
            let (stream, indices) = geometry(&a, fine, i);
            let mut width = 0f32;
            for &idx in indices {
                let pos = stream.vertices[idx as usize].pos[0];
                width = width.max(world.transform_vector3(Vec3::X * pos).length());
            }
            widths.push(width)
        }
        if let Some(ref original) = observed {
            assert_eq!(original, &widths);
        }
        observed = Some(widths);
    }
}

#[test]
fn ordered_fallback_preserves_only_accepted_rights_and_detachment_restores_regions() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    body(&root.0, &mut p);
    light(&root.0, &mut p);
    let parts = json!({"prop":{"options":[
        {"asset":"absent","socket":"grip"},
        {"asset":"lamp","socket":"grip","kind":"book"},
        {"asset":"lamp","socket":"grip","kind":"lantern","fit":{"height":[0.5,1.1]}},
        {"asset":"lamp","socket":"grip","kind":"lantern","fit":{"height":[1.5,2.1]},"hide":["hat"]}]},
        "hat":{"optional":true,"options":[{"asset":"missing","socket":"head"}]}});
    let options = json!({"id":"body","parts":parts,"profile":grip()});
    let preview = character(&root.0, &p, "rev", &options).unwrap();
    assert_eq!(preview["compatible"], true);
    let choices = &preview["summary"]["choices"];
    assert_eq!(choices[0]["selected"], Value::Null);
    assert_eq!(choices[1]["rejected"].as_array().unwrap().len(), 3);
    assert_eq!(preview["summary"]["hiddenBodyPieces"], json!([1]));
    let made = assemble(
        &root.0,
        &mut p,
        &json!({"id":"equipped","source":"body","parts":parts,"profile":grip()}),
    )
    .unwrap();
    assert_eq!(made["digest"], preview["summary"]["proposedDigest"]);
    assert_eq!(made["distribute"], false);
    assert_eq!(made["inputs"].as_array().unwrap().len(), 2);
    assert!(made["license"].as_str().unwrap().contains("Project only"));
    assert_eq!(
        p.assets["body"].settings["motion"],
        p.assets["equipped"].settings["motion"]
    );
    let undone = assemble(
        &root.0,
        &mut p,
        &json!({"id":"restored","source":"equipped","parts":{"prop":null}}),
    )
    .unwrap();
    assert_eq!(undone["distribute"], true);
    assert_eq!(undone["inputs"].as_array().unwrap().len(), 1);
    let fresh = assemble(
        &root.0,
        &mut p,
        &json!({"id":"plain","source":"body","profile":grip()}),
    )
    .unwrap();
    assert_eq!(fresh["digest"], undone["digest"]);
    let compatible = compatibility(
        &root.0,
        &p,
        "rev",
        &json!({"id":"plain","replacement":"equipped"}),
    )
    .unwrap();
    assert_eq!(compatible["compatible"], true, "{compatible}");
    let q = cast(
        &p,
        "rev",
        &json!({"requires":{"actions":["greet"],"roles":["head"],
        "accepts":["lantern"],"parts":["prop"],"fit":{"height":[1.6,2.1]}},"includeRejected":true}),
    )
    .unwrap();
    assert_eq!(q["registered"], 3);
    assert_eq!(q["matching"], 1);
    assert_eq!(q["rows"][0]["matchingSockets"], json!(["grip"]));
    assert_eq!(
        cast(&p, "rev", &json!({"requires":{"distribute":true}})).unwrap()["matching"],
        2
    );
    let bad =
        json!({"id":"broken","source":"body","parts":{"bad":{"asset":"lamp","socket":"unknown"}}});
    let error = assemble(&root.0, &mut p, &bad).unwrap_err();
    assert_eq!(
        engine::error::message("models.assemble", &error)["code"],
        "incompatible_character"
    );
    assert!(!p.assets.contains_key("broken"));
    p.assets.remove("lamp");
    assert!(character(&root.0, &p, "rev", &json!({"id":"equipped"})).is_ok());
    assert!(assemble(&root.0, &mut p, &json!({"id":"bad","source":"equipped"})).is_err());
    assert!(
        assemble(
            &root.0,
            &mut p,
            &json!({"id":"safe","source":"equipped","parts":{"prop":null}})
        )
        .is_ok()
    );
}

#[test]
fn outfit_reuses_existing_palette_and_rejects_misaligned_binds() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    body(&root.0, &mut p);
    let source = load(&root.0, &p.assets["body"]).unwrap().imported;
    let replacements = json!({"torso":{"asset":"body","pieces":[0],"hide":["chest"]}});
    let result = assemble(
        &root.0,
        &mut p,
        &json!({"source":"body","id":"coat","profile":grip(),"parts":replacements}),
    )
    .unwrap();
    let c = &result["character"]["parts"]["torso"];
    assert_eq!(c["alignment"]["mode"], "skin");
    let copy = load(&root.0, &p.assets["coat"]).unwrap().imported;
    assert_eq!(copy.model.rig.joint_count(), source.model.rig.joint_count());
    assert_eq!(copy.model.rig.skins.len(), source.model.rig.skins.len());
    let part = c["pieces"][0].as_u64().unwrap() as usize;
    let points = |data: &Imported, index: usize, fine: bool| {
        let (mesh, indices) = geometry(data, fine, index);
        let mut pose = Pose::default();
        data.model
            .rig
            .sample(&data.stream.keys, Some(0), 0.75, false, &mut pose);
        indices
            .iter()
            .map(|&i| {
                let v = &mesh.vertices[i as usize];
                model_point(
                    correction(&data.model),
                    &data.model.pieces[index],
                    &pose,
                    v,
                    v.pos.into(),
                )
            })
            .collect::<Vec<_>>()
    };
    for fine in [false, true] {
        let a = points(&source, 0, fine);
        let b = points(&copy, part, fine);
        assert_eq!(a.len(), b.len());
        assert!(a.iter().zip(&b).all(|(a, b)| a.distance(*b) < 1e-6));
    }
    let bad = character(
        &root.0,
        &p,
        "rev",
        &json!({"id":"body","profile":grip(),"parts":{
        "torso":{"asset":"body","pieces":[0],"translation":[0.3,0.,0.]}}}),
    )
    .unwrap();
    assert_eq!(bad["compatible"], false);
    assert!(
        bad["issues"][0]["rejected"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("landmark")
    );
    let fit = character(
        &root.0,
        &p,
        "rev",
        &json!({"id":"coat","table":"fit","clip":"rig-check","seconds":0.75}),
    )
    .unwrap();
    assert_eq!(fit["rows"][0]["complete"], true);
    assert!(fit["rows"][0]["testedPartTriangles"].as_u64().unwrap() > 0);
}

#[test]
fn packed_expressions_mix_from_rest_without_touching_action_clocks() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    body(&root.0, &mut p);
    let mut data = Source::from_package(load(&root.0, &p.assets["body"]).unwrap()).unwrap();
    let index = data.rig.nodes.len();
    data.rig.nodes.push(Node {
        name: "face".into(),
        ..Default::default()
    });
    let names = [
        "mouthSmileLeft",
        "mouthSmileRight",
        "eyeBlinkLeft",
        "eyeBlinkRight",
        "browRaise",
    ];
    data.rig.morphs.insert(
        index,
        names
            .iter()
            .enumerate()
            .map(|(i, &name)| MorphTarget {
                name: name.into(),
                weight: if i == 0 { 0.1 } else { 0. },
                wrinkle: [0.; 4],
            })
            .collect(),
    );
    let head = &mut data.pieces[1];
    head.node = Some(index);
    head.targets = names
        .iter()
        .map(|_| {
            vec![
                RawDelta {
                    position: Vec3::Z * 0.001,
                    normal: Vec3::ZERO
                };
                head.vertices.len()
            ]
        })
        .collect();
    let package = data.finish("face", &json!({"coarseTriangles":50})).unwrap();
    let mut inputs = Inputs::default();
    inputs.read(&p, "body").unwrap();
    publish(
        &root.0,
        &mut p,
        "expressive",
        inputs,
        json!({"importer":2}),
        package,
        false,
    )
    .unwrap();
    let profile = json!({"expressions":{"wink":[{"node":"face","target":"eyeBlinkRight","weight":1.},
        {"node":"face","target":"#4","weight":0.5}]},"actions":{"gesture":"rig-check"}});
    assemble(
        &root.0,
        &mut p,
        &json!({"id":"actor","source":"expressive","profile":profile}),
    )
    .unwrap();
    let c = character(
        &root.0,
        &p,
        "rev",
        &json!({"id":"actor","table":"controls","action":"gesture",
        "seconds":0.75,"expressions":{"smile":0.5,"wink":0.6}}),
    )
    .unwrap();
    assert_eq!(c["pose"]["layers"], 2);
    let query = inspect(
        &root.0,
        &p,
        "rev",
        "models.pose",
        &json!({"id":"actor","table":"morphs",
        "clip":"rig-check","seconds":0.75,"animation":c["pose"]["animation"]}),
    )
    .unwrap();
    for (v, w) in query["rows"]
        .as_array()
        .unwrap()
        .iter()
        .zip([0.55, 0.5, 0., 0.6, 0.3])
    {
        assert!((v["weight"].as_f64().unwrap() - w).abs() < 1e-6, "{v}")
    }
    assert_eq!(
        cast(
            &p,
            "rev",
            &json!({"requires":{"expressions":["smile","wink"]}})
        )
        .unwrap()["matching"],
        1
    );
    let unknown = character(
        &root.0,
        &p,
        "rev",
        &json!({"id":"actor","expressions":{"other":0.5}}),
    );
    assert!(unknown.is_err());
}

#[test]
fn a_reusable_face_module_drives_both_lods_and_can_be_detached() {
    let dir = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    body(&dir.0, &mut p);
    light(&dir.0, &mut p);
    let mut src = Source::from_package(load(&dir.0, &p.assets["lamp"]).unwrap()).unwrap();
    src.rig.nodes.push(Node {
        name: "plate".into(),
        ..Default::default()
    });
    src.rig.morphs.insert(
        0,
        vec![MorphTarget {
            name: "smile".into(),
            weight: 0.,
            wrinkle: [0.; 4],
        }],
    );
    let part = &mut src.pieces[0];
    part.node = Some(0);
    part.targets = vec![vec![
        RawDelta {
            position: Vec3::Y * 0.015,
            normal: Vec3::ZERO
        };
        part.vertices.len()
    ]];
    let package = src.finish("face", &json!({"coarseTriangles":18})).unwrap();
    let mut inputs = Inputs::default();
    inputs.read(&p, "lamp").unwrap();
    publish(
        &dir.0,
        &mut p,
        "plate",
        inputs,
        json!({"importer":2}),
        package,
        false,
    )
    .unwrap();
    let made = assemble(
        &dir.0,
        &mut p,
        &json!({"id":"guide","source":"body",
        "profile":{"expressions":{"grin":[{"node":"part.face.0","target":"#0","weight":0.87}]}},
        "parts":{"face":{"asset":"plate","socket":"head","scale":[1.,2.,1.],"maxCrossingTriangles":500}}}),
    )
    .unwrap();
    let index = made["character"]["parts"]["face"]["pieces"][0]
        .as_u64()
        .unwrap() as usize;
    let q = character(
        &dir.0,
        &p,
        "r",
        &json!({"id":"guide","table":"controls","expressions":{"smile":0.75}}),
    )
    .unwrap();
    assert_eq!(q["rows"][0]["name"], "part.face.0");
    assert_eq!(q["rows"][0]["sample"], 0.75);
    assert_eq!(q["rows"][1]["sample"], 0.75);
    for lod in ["coarse", "fine"] {
        let point = |weight: f32| {
            let pose=inspect(&dir.0,&p,"r","models.pose",&json!({"id":"guide","table":"vertices","piece":index,
                "limit":1,"lod":lod,"animation":{"layers":[{"clip":"expression.smile","weight":weight,"additive":true}]}})).unwrap();
            v3(&pose["rows"][0]["position"])
        };
        assert!((point(1.).distance(point(0.)) - 0.03).abs() < 1e-6);
    }
    assemble(
        &dir.0,
        &mut p,
        &json!({"id":"blank","source":"guide","parts":{"face":null}}),
    )
    .unwrap();
    let q = cast(&p, "r", &json!({"requires":{"expressions":["smile"]}})).unwrap();
    assert_eq!(q["registered"], 2);
    assert_eq!(q["matching"], 1);
    let b = character(&dir.0, &p, "r", &json!({"id":"blank"})).unwrap();
    assert!(b["summary"]["skeleton"]["inactiveExpressions"]["grin"].is_string());
    let reattached=assemble(&dir.0,&mut p,&json!({"id":"restored","source":"blank",
        "parts":{"face":{"asset":"plate","socket":"head","scale":[1.,2.,1.],"maxCrossingTriangles":500}}})).unwrap();
    assert_eq!(reattached["digest"], made["digest"]);
    let q = cast(&p, "r", &json!({"requires":{"expressions":["grin"]}})).unwrap();
    assert_eq!(q["matching"], 2);
}

#[test]
fn crossing_budget_gates_each_option_before_accepting_a_fallback() {
    let dir = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    body(&dir.0, &mut p);
    light(&dir.0, &mut p);
    let profile = grip();
    let intersect = json!({"asset":"lamp","socket":"chest","translation":[0.03,0.08,0.125],
        "maxCrossingTriangles":0});
    let clear = json!({"asset":"lamp","socket":"chest","translation":[0.,0.1,0.5],
        "maxCrossingTriangles":0});
    let plan = character(
        &dir.0,
        &p,
        "r",
        &json!({"id":"body","profile":profile,
        "parts":{"pin":{"options":[intersect,clear]}},"table":"fit"}),
    )
    .unwrap();
    assert_eq!(plan["compatible"], true);
    assert!(
        plan["summary"]["choices"][0]["rejected"][0]["reason"]
            .as_str()
            .is_some_and(|e| e.contains("crossing part triangles")),
        "{}",
        plan["summary"]["choices"]
    );
    let report = &plan["summary"]["parts"]["pin"]["alignment"]["bindFit"];
    for level in ["fine", "coarse"] {
        assert_eq!(report[level]["crossingPartTriangles"], 0);
        assert!(report[level]["testedPartTriangles"].as_u64().unwrap() > 0);
    }
    assert_eq!(plan["rows"][0]["crossingPairs"], 0);
    let mut hidden = intersect;
    hidden["hide"] = json!(["chest"]);
    let trial = character(
        &dir.0,
        &p,
        "r",
        &json!({"id":"body","profile":profile,
        "parts":{"pin":hidden},"table":"fit"}),
    )
    .unwrap();
    assert_eq!(trial["compatible"], true, "{}", trial["issues"]);
    let mut skin =
        json!({"asset":"body","pieces":[0],"hide":["chest"],"maxCrossingTriangles":5000});
    let dressed = character(
        &dir.0,
        &p,
        "r",
        &json!({"id":"body","profile":profile,
        "parts":{"jacket":skin},"table":"fit"}),
    )
    .unwrap();
    assert_eq!(
        dressed["summary"]["parts"]["jacket"]["alignment"]["bindFit"]["fine"]["crossingPairs"],
        dressed["rows"][0]["crossingPairs"]
    );
    skin["reference"] = json!("other");
    let mismatch = character(
        &dir.0,
        &p,
        "r",
        &json!({"id":"body","profile":profile,
        "parts":{"jacket":skin}}),
    )
    .unwrap();
    assert_eq!(mismatch["compatible"], false);
}

#[test]
fn paints_only_named_regions_and_keeps_live_surface_permissions() {
    let dir = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    body(&dir.0, &mut p);
    light(&dir.0, &mut p);
    paint(
        &dir.0,
        &mut p,
        "green",
        11,
        [60, 220, 80, 255],
        material::FABRIC,
    );
    p.assets.get_mut("green").unwrap().distribute = false;
    let mut profile = grip();
    profile["materials"] = json!({"chest":{"surface":"green","color":"#fff9dd","roughness":0.625,"repeat":4},
        "hat":{"metallic":0.625}});
    let options = json!({"prop":{"options":[
        {"asset":"lamp","socket":"head","material":{"surface":"missing"}},
        {"asset":"lamp","socket":"head","material":{"surface":"green","glow":[1.,2.,3.]}}]}});
    let made = assemble(
        &dir.0,
        &mut p,
        &json!({"source":"body","id":"costume","profile":profile,"parts":options}),
    )
    .unwrap();
    assert_eq!(
        made["character"]["choices"][0]["rejected"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(made["inputs"].as_array().unwrap().len(), 3);
    assert_eq!(made["distribute"], false);
    let kit = load(&dir.0, &p.assets["costume"]).unwrap();
    let pieces = &kit.imported.model.pieces;
    let chest = &pieces[0].material;
    assert!(chest.texture.is_some() && chest.average[1] > 0.55);
    assert_eq!(chest.roughness, 0.625);
    assert_eq!(chest.repeat, 4.);
    assert!(pieces[1].material.texture.is_none());
    assert_eq!(pieces[1].material.metallic, 0.625);
    let prop = &pieces.last().unwrap().material;
    assert_eq!(prop.glow, [1., 2., 3.]);
    assert_eq!(prop.texture, chest.texture);
    assert_eq!(kit.maps.len(), 1);
    let base = assemble(
        &dir.0,
        &mut p,
        &json!({"id":"base","source":"costume","parts":{"prop":null}}),
    )
    .unwrap();
    assert_eq!(base["distribute"], false);
    assert_eq!(base["inputs"].as_array().unwrap().len(), 2);
    paint(
        &dir.0,
        &mut p,
        "green",
        11,
        [33, 118, 30, 255],
        material::FABRIC,
    );
    let fail = assemble(&dir.0, &mut p, &json!({"id":"stale","source":"base"})).unwrap_err();
    assert!(fail.to_string().contains("changed"));
    let ok = assemble(
        &dir.0,
        &mut p,
        &json!({"id":"renewed","source":"base","profile":profile}),
    )
    .unwrap();
    assert_eq!(ok["distribute"], true);
    assert_ne!(ok["digest"], base["digest"]);
    let hidden = assemble(
        &dir.0,
        &mut p,
        &json!({"id":"no-jacket","source":"base",
        "parts":{"duplicate":{"asset":"body","pieces":[1],"hide":["chest"]}}}),
    )
    .unwrap();
    assert_eq!(hidden["inputs"].as_array().unwrap().len(), 1);
}

#[test]
fn coincident_skin_zones_stay_separate_across_welding_smoothing_and_reduction() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    let item = block([0.5, 1., 0.5], [0., 0.5, 0.]);
    let grouped = json!({"parts":[item,item,item]});
    let rig = json!({"type":"chain","segments":4,"smooth":8,"zones":[
        {"pieces":[0],"joints":["#0"]},
        {"pieces":[1],"joints":["joint_3"]},
        {"pieces":[2],"joints":["joint_1","joint_2"]}]});
    let result = prepare(
        &root.0,
        &mut p,
        &args(
            "set",
            grouped.clone(),
            json!({"rig":rig,"coarseTriangles":75}),
        ),
    )
    .unwrap();
    let report = &result["report"]["preparation"]["rigging"]["weights"];
    assert_eq!(report["zones"][0]["rigid"], true);
    assert_eq!(report["zones"][2]["rigid"], false);
    let data = load(&root.0, &p.assets["set"]).unwrap().imported;
    assert!(data.model.detail.is_some());
    for (i, allowed) in [vec![0], vec![3], vec![1, 2]].into_iter().enumerate() {
        for level in [false, true] {
            let (mesh, list) = geometry(&data, level, i);
            for &idx in list {
                let v = &mesh.vertices[idx as usize];
                assert_eq!(v.weights.iter().map(|&w| w as usize).sum::<usize>(), 255);
                for (&j, w) in v.joints.iter().zip(v.weights) {
                    assert!(w == 0 || allowed.contains(&j));
                }
            }
        }
    }
    for zone in [
        json!({"pieces":[0,0],"joints":["joint_0"]}),
        json!({"pieces":[1],"joints":["joint_0","#0"]}),
        json!({"pieces":[2],"joints":["unknown"]}),
        json!({"pieces":[3],"joints":["joint_1"]}),
        json!({"pieces":[0],"joints":[]}),
    ] {
        let query = args(
            "bad",
            grouped.clone(),
            json!({"rig":{"type":"chain","segments":4,"zones":[zone]}}),
        );
        assert!(prepare(&root.0, &mut p, &query).is_err());
        assert!(!p.assets.contains_key("bad"));
    }
}

#[test]
fn socket_weight_clips_follow_selection_repacking_and_detachment() {
    let root=Workspace::new();
    let dir=&root.0;
    let mut p=engine::project::template("blank").unwrap();
    body(dir,&mut p);
    let panel=json!({"kind":"drape","fabric":"linen","segments":[8,6],
        "motion":{"name":"flutter","samples":8,"seconds":1.2}});
    let prepared=prepare(dir,&mut p,&args("scarf",panel,json!({"coarseTriangles":39}))).unwrap();
    assert_eq!(prepared["report"]["preparation"]["drape"]["samples"],8);
    let config=grip();
    let part=json!({"asset":"scarf","socket":"grip","kind":"lantern",
        "clips":{"flutter":"breeze"},"rotation":[0.1,0.24,0.,1.]});
    let mut invalid=part.clone();
    invalid["clips"]["flutter"]=json!("rig-check");
    let mut missing=part.clone();
    missing["clips"]=json!({"absent":"breeze"});
    let resp=assemble(dir,&mut p,&json!({"id":"heading","source":"body","profile":config,
        "parts":{"banner":{"options":[invalid,missing,part]}}})).unwrap();
    let c=&resp["character"];
    assert_eq!(c["choices"][0]["rejected"].as_array().unwrap().len(),2);
    assert_eq!(c["parts"]["banner"]["ignoredClips"],0);
    assert_eq!(c["parts"]["banner"]["alignment"]["clips"]["flutter"],"breeze");
    let out=load(dir,&p.assets["heading"]).unwrap().imported;
    let rig=&out.model.rig;
    let morph=rig.node_index("part.banner.0").unwrap();
    assert_eq!(rig.nodes[morph].parent,rig.node_index("socket.grip"));
    let wind=rig.clip_index("breeze").unwrap();
    let prior=rig.clip_index("rig-check").unwrap();
    assert!(rig.clips[wind].channels.iter().all(|c|c.node==morph && matches!(c.path,Path::Weights(_))));
    let mut pose=Pose::default();
    rig.sample(&out.stream.keys,Some(wind),0.155,true,&mut pose);
    assert!((pose.weights(Some(morph)).iter().sum::<f32>()-1.).abs()<1e-5);
    rig.sample(&out.stream.keys,Some(prior),0.155,true,&mut pose);
    assert_eq!(pose.weights(Some(morph)),[0.;8]);
    let shot=character(dir,&p,"R",&json!({"id":"heading","action":"breeze","seconds":0.19})).unwrap();
    assert_eq!(shot["summary"]["skeleton"]["actions"]["breeze"],"breeze");
    let again=assemble(dir,&mut p,&json!({"source":"heading","id":"again"})).unwrap();
    assert_eq!(again["digest"],resp["digest"]);
    let removed=assemble(dir,&mut p,&json!({"source":"heading","id":"removed","parts":{"banner":null}})).unwrap();
    assert!(removed["character"]["skeleton"]["actions"].get("breeze").is_none());
    assert_eq!(removed["inputs"].as_array().unwrap().len(),1);
}

