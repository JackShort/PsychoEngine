//! Every test here runs on the synthetic export in `fixture.rs`. None of
//! them proves anything about a real MetaHuman beyond the structure that
//! fixture copies from Epic's public documentation.
use super::fixture::{self, CORRECTIVES, Fixture, NAME, POSE_CLIP};
use super::*;
use std::path::PathBuf;
use std::sync::OnceLock;

fn standard() -> &'static [u8] {
    static ZIP: OnceLock<Vec<u8>> = OnceLock::new();
    ZIP.get_or_init(|| Fixture::default().zip())
}
fn cook(bytes: &[u8], settings: Value) -> Result<Package> {
    super::super::convert("Aria.zip", bytes, &settings)
}
fn texts(v: &Value) -> Vec<&str> {
    v.as_array().unwrap().iter().filter_map(Value::as_str).collect()
}
fn mentions(v: &Value, needle: &str) -> bool {
    texts(v).iter().any(|s| s.contains(needle))
}
fn part_index(package: &Package, part: &str) -> usize {
    let parts = texts(&package.report["metahuman"]["pieces"]);
    assert_eq!(parts.len(), package.imported.model.pieces.len());
    parts.iter().position(|p| *p == part).unwrap_or_else(|| panic!("no {part} piece in {parts:?}"))
}
fn family(package: &Package, part: &str) -> Family {
    package.imported.model.pieces[part_index(package, part)]
        .material
        .shading
        .map_or(Family::Standard, |s| s.family)
}
/// Where the engine puts each vertex of a piece for a pose, in metres.
fn surface(package: &Package, piece: usize, pose: &Pose) -> BTreeMap<u32, Vec3> {
    let a = &package.imported;
    let (p, g) = (&a.model.pieces[piece], &a.stream);
    let fit = a.model.correction.map_or(Mat4::IDENTITY, |m| Mat4::from_cols_array(&m));
    g.indices[p.first as usize..(p.first + p.count) as usize]
        .iter()
        .map(|&v| {
            let (x, _) = p.deformed(g, false, v, pose);
            let vertex = &g.vertices[v as usize];
            let at = match p.skin {
                Some(skin) => vertex
                    .joints
                    .iter()
                    .zip(vertex.weights)
                    .filter(|(_, w)| *w > 0)
                    .map(|(&j, w)| {
                        pose.joints[pose.starts[skin] + j as usize].transform_point3(x)
                            * (w as f32 / 255.)
                    })
                    .sum(),
                None => p.node.map_or(x, |n| pose.world[n].transform_point3(x)),
            };
            (v, fit.transform_point3(at))
        })
        .collect()
}
/// At rest, skinning maps bind positions by one fixed transform: the fit
/// from source units to metres. The body's pelvis gives that transform.
fn assert_rest_surface(package: &Package, pose: &Pose) {
    let a = &package.imported;
    let rig = &a.model.rig;
    let pelvis = rig.node_index("pelvis").unwrap();
    let body = &a.model.pieces[part_index(package, "body")];
    let skin = body.skin.unwrap();
    let slot = rig.skins[skin].joints.iter().position(|j| *j == pelvis).unwrap();
    let bind_to_model = a.model.correction.map_or(Mat4::IDENTITY, |m| Mat4::from_cols_array(&m))
        * pose.joints[pose.starts[skin] + slot];
    let mut checked = 0;
    for piece in 0..a.model.pieces.len() {
        for (v, at) in surface(package, piece, pose) {
            let bind = bind_to_model.transform_point3(Vec3::from_array(a.stream.vertices[v as usize].pos));
            assert!(at.distance(bind) < 2e-4, "piece {piece} vertex {v}: {at} against {bind}");
            checked += 1;
        }
    }
    assert!(checked > 1000);
}
fn rest(package: &Package) -> Pose {
    let mut pose = Pose::default();
    let a = &package.imported;
    a.model.rig.sample(&a.stream.keys, None, 0., false, &mut pose);
    pose
}
/// The largest movement of a piece between two poses, and where it went.
fn movement(package: &Package, piece: usize, from: &Pose, to: &Pose) -> (f32, Vec3) {
    let (a, b) = (surface(package, piece, from), surface(package, piece, to));
    a.iter()
        .map(|(v, p)| b[v] - *p)
        .max_by(|x, y| x.length().total_cmp(&y.length()))
        .map_or((0., Vec3::ZERO), |d| (d.length(), d))
}
fn with_shape(package: &Package, node: usize, target: &str, weight: f32) -> Pose {
    let rig = &package.imported.model.rig;
    let mut pose = rest(package);
    let index = rig.morph_index(node, target).unwrap_or_else(|| panic!("no target {target}"));
    pose.morphs.get_mut(&node).unwrap()[index] = weight;
    pose
}
fn face_node(package: &Package) -> usize {
    let rig = &package.imported.model.rig;
    *rig.morphs.keys().next().expect("a node with blend shapes")
}

struct Workspace(PathBuf);
impl Workspace {
    fn new() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "engine-metahuman-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join("assets")).unwrap();
        Self(path)
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn fixture_has_the_documented_structure() {
    let files = Fixture::default().files();
    let inventory = Inventory::read(&files).unwrap();
    let face = inventory.models.iter().find(|m| m.path.contains("FaceMesh")).unwrap();
    let body = inventory.models.iter().find(|m| m.path.contains("BodyMesh")).unwrap();
    assert_eq!(face.joints.iter().filter(|j| names::facial(j)).count(), 713);
    assert_eq!((face.meshes.len(), body.meshes.len()), (8, 4));
    let level0 = face.meshes.iter().find(|m| m.name.ends_with("LOD0")).unwrap();
    assert_eq!(level0.shapes.len(), CORRECTIVES);
    assert_eq!(level0.sections.len(), 9);
    assert_eq!(level0.max_influences, 8);
    assert!(face.meshes.iter().filter(|m| !m.name.ends_with("LOD0")).all(|m| m.shapes.is_empty()));
    let level7 = face.meshes.iter().find(|m| m.name.ends_with("LOD7")).unwrap();
    assert_eq!(
        level7.sections.iter().map(|s| s.material.as_str()).collect::<Vec<_>>(),
        ["MI_Face_Skin_Baked_LOD7", "MI_Teeth_Baked", "MI_EyeL_Baked", "MI_EyeR_Baked"]
    );
    assert_eq!(face.clips, [POSE_CLIP]);
    for joint in ["pelvis", "spine_05", "neck_02", "head"] {
        assert!(face.joints.iter().any(|j| j == joint) && body.joints.iter().any(|j| j == joint));
    }
}

#[test]
fn recognition_leaves_ordinary_models_alone() {
    let mut doc = fbx_writer::Document::new();
    let joint = doc.joint("arm", 0, [0., 0., 10.], [0.; 3]);
    let mut mesh = fbx_writer::Mesh::default();
    mesh.add_box([0., 0., 10.], [10., 10., 20.], 1, |_| vec![(0, 1.)]);
    let material = doc.material("paint");
    doc.mesh("crate", 0, &mesh, &[material], &[(joint, Mat4::from_translation(Vec3::Z * 10.))]);
    let plain = doc.finish();
    let package = super::super::convert("crate.fbx", &plain, &json!({})).unwrap();
    assert!(package.report.get("metahuman").is_none());
    // Forcing the path works on any skinned model and says what it found.
    let forced = super::super::convert("crate.fbx", &plain, &json!({"metahuman":true})).unwrap();
    assert_eq!(forced.report["metahuman"]["detected"], json!([]));
    assert_eq!(forced.report["metahuman"]["pieces"], json!(["other"]));
    // Turning it off hands the archive back to the single-model importer,
    // which needs one file to be named.
    assert!(cook(standard(), json!({"metahuman":false})).is_err());
    let body = format!("{NAME}/SKM_{NAME}_BodyMesh.fbx");
    let single = cook(standard(), json!({"metahuman":false,"file":body})).unwrap();
    assert!(single.report.get("metahuman").is_none());
    for bad in [
        json!({"metahuman":{"lod":"finest"}}),
        json!({"metahuman":{"faceJoints":"some"}}),
        json!({"metahuman":{"textureEdge":4096}}),
        json!({"metahuman":{"budgetMiB":64}}),
        json!({"metahuman":{"unknown":1}}),
        json!({"metahuman":{"poses":{"clip":"missing"}}}),
        json!({"metahuman":"yes"}),
    ] {
        assert!(cook(standard(), bad.clone()).is_err(), "{bad}");
    }
}

#[test]
fn a_dcc_export_without_meshes_is_refused_with_the_reason() {
    let mut files = BTreeMap::new();
    files.insert("Aria/head.dna".to_string(), b"not a real DNA".to_vec());
    files.insert("Aria/body.dna".to_string(), b"not a real DNA".to_vec());
    files.insert("Aria/Maps/Head_Basecolor.png".to_string(), fixture::png(4, [200, 150, 130, 255], false));
    let error = cook(&fixture::pack(&files), json!({})).err().unwrap().to_string();
    assert!(error.contains("DNA") && error.contains("FBX"), "{error}");
}

#[test]
fn body_and_face_files_become_one_skeleton_with_drivable_face_joints() {
    let package = cook(standard(), json!({})).unwrap();
    let report = &package.report["metahuman"];
    assert_eq!(report["detected"], json!(["713 FACIAL_ joints"]));
    assert_eq!(report["files"]["read"].as_array().unwrap().len(), 3);
    assert_eq!(report["skeleton"]["mergedJoints"], 10);
    assert_eq!(report["skeleton"]["facialJoints"], 713);
    let rig = &package.imported.model.rig;
    let count = |name: &str| rig.nodes.iter().filter(|n| n.name == name).count();
    for name in [
        "root", "pelvis", "spine_01", "spine_02", "spine_03", "spine_04", "spine_05", "neck_01",
        "neck_02", "head", "clavicle_l", "upperarm_l", "lowerarm_l", "hand_l", "thigh_r", "calf_r",
        "foot_l", "foot_r", "ball_l", names::JAW, names::EYE_LEFT, names::EYE_RIGHT,
    ] {
        assert_eq!(count(name), 1, "{name}");
    }
    let facial = rig.nodes.iter().filter(|n| names::facial(&n.name)).count();
    assert_eq!(facial, report["skeleton"]["keptFacial"].as_array().unwrap().len());
    assert!((3..=4).contains(&facial));
    // The jaw hangs from the body's own head joint, not a second copy.
    let mut chain = vec![];
    let mut at = rig.node_index(names::JAW);
    while let Some(i) = at {
        chain.push(rig.nodes[i].name.as_str());
        at = rig.nodes[i].parent;
    }
    for name in ["head", "neck_02", "spine_05", "pelvis", "root"] {
        assert!(chain.contains(&name), "{chain:?}");
    }
    assert_eq!(report["skeleton"]["roles"]["jaw"], names::JAW);
    assert_eq!(report["skeleton"]["roles"]["chest"], "spine_04");
    assert_eq!(report["skeleton"]["retargetMaps"]["humanoid"]["chest"], "spine_04");
    assert_eq!(report["skeleton"]["retargetMaps"]["mixamo"]["mixamorig:Hips"], "pelvis");
    assert!(mentions(&report["mapped"], "10 joints shared by the body and face files"));
    assert!(mentions(&report["approximated"], "face joints folded into"));
    assert!(mentions(&report["approximated"], "have up to 8 skin influences"));
    assert!(!texts(&package.report["warnings"]).iter().any(|w| w.contains("stay separate")));
    // Folding joints must not move the surface: at rest every vertex of
    // every piece is still where the body's untouched joints put it.
    let pose = rest(&package);
    assert_rest_surface(&package, &pose);
    // The fitted character stands about 1.8 m tall on the ground.
    let (lo, hi) = (0..package.imported.model.pieces.len())
        .flat_map(|i| surface(&package, i, &pose).into_values())
        .fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(lo, hi), p| (lo.min(p), hi.max(p)));
    assert!((hi.y - lo.y - 1.82).abs() < 0.03 && lo.y.abs() < 0.02, "{lo} {hi}");
}

#[test]
fn every_face_joint_can_be_kept_on_request() {
    let package = cook(standard(), json!({"metahuman":{"faceJoints":"all","lod":{"face":3}}})).unwrap();
    let rig = &package.imported.model.rig;
    let facial = rig.nodes.iter().filter(|n| names::facial(&n.name)).count();
    assert!(facial > 200, "{facial}");
    assert!(texts(&package.report["warnings"]).iter().any(|w| w.contains("face joints are kept")));
    assert_rest_surface(&package, &rest(&package));
}

#[test]
fn level_of_detail_follows_the_triangle_budget_or_the_request() {
    let chosen = |package: &Package| {
        ["face", "body", "hair"].map(|k| package.report["metahuman"]["lod"][k]["chosen"].as_u64().unwrap())
    };
    // The fixture is small, so the default budget keeps the finest levels.
    let fine = cook(standard(), json!({})).unwrap();
    assert_eq!(chosen(&fine), [0, 0, 0]);
    assert_eq!(fine.report["metahuman"]["lod"]["face"]["available"], json!([0, 1, 2, 3, 4, 5, 6, 7]));
    // A tight budget picks the coarsest authored level that still has each
    // component's share, so the simplifier has little left to do.
    let tight = cook(standard(), json!({"triangles":2000})).unwrap();
    assert_eq!(chosen(&tight), [1, 1, 1]);
    let report = &tight.report["metahuman"];
    assert!(report["lod"]["face"]["reason"].as_str().unwrap().starts_with("coarsest authored level"));
    assert!(mentions(&report["dropped"], "7 other authored face levels of detail"));
    assert!(mentions(&report["dropped"], "3 other authored body levels of detail"));
    let rig = &tight.imported.model.rig;
    assert!(rig.node_index(&format!("SKM_{NAME}_FaceMesh_LOD1")).is_some());
    assert!(rig.node_index(&format!("SKM_{NAME}_FaceMesh_LOD0")).is_none());
    assert!(texts(&report["pieces"]).contains(&"cartilage"));
    // Level 0 correctives are not even counted when level 0 is not read.
    assert_eq!(report["face"]["shapes"]["source"], 0);
    // Poses still bake at a coarser level, on fewer joints.
    assert_eq!(report["face"]["poses"]["nodes"][0]["poses"], 51);
    let asked = cook(standard(), json!({"metahuman":{"lod":{"face":3,"body":2}}})).unwrap();
    assert_eq!(chosen(&asked), [3, 2, 0]);
    let report = &asked.report["metahuman"];
    assert_eq!(report["lod"]["face"]["reason"], "requested in metahuman.lod");
    assert!(!texts(&report["pieces"]).contains(&"cartilage"));
    assert!(report["materials"].as_array().unwrap().iter().any(|m| m["material"] == "MI_Face_Skin_Baked_LOD3"));
    // A level the export lacks falls back to the nearest one and says so.
    let far = cook(standard(), json!({"metahuman":{"lod":9,"poses":false}})).unwrap();
    assert_eq!(chosen(&far), [7, 3, 2]);
    assert_eq!(far.report["metahuman"]["lod"]["body"]["reason"], "level 9 is not in the export");
    assert_eq!(texts(&far.report["metahuman"]["pieces"]), ["body", "head", "teeth", "eye", "eye", "hairCards"]);
}

#[test]
fn parts_get_their_material_family_and_textures() {
    let package = cook(standard(), json!({})).unwrap();
    let report = &package.report["metahuman"];
    assert_eq!(
        texts(&report["pieces"]),
        ["body", "head", "teeth", "eye", "eye", "eyelashes", "cartilage", "hairCards"]
    );
    for (part, expected) in [
        ("body", Family::Skin),
        ("head", Family::Skin),
        ("cartilage", Family::Skin),
        ("teeth", Family::Clearcoat),
        ("eye", Family::Eye),
        ("eyelashes", Family::Hair),
        ("hairCards", Family::Hair),
    ] {
        assert_eq!(family(&package, part), expected, "{part}");
    }
    let pieces = &package.imported.model.pieces;
    let piece = |part: &str| &pieces[part_index(&package, part)].material;
    // Skin and teeth are textured. Eyelashes and hair cards are cut out by
    // their coverage maps and tinted with one hair colour.
    assert!(piece("head").texture.is_some() && piece("body").texture.is_some());
    assert_ne!(piece("head").texture, piece("body").texture);
    assert!(piece("teeth").texture.is_some());
    assert!(piece("eyelashes").cutoff > 0. && piece("hairCards").cutoff > 0.);
    let tint = art::linear(art::to_rgb("#3b2a20")).to_array();
    assert_eq!(piece("hairCards").color[..3], tint);
    assert_eq!(piece("eyelashes").color[..3], tint);
    let row = |name: &str| {
        report["materials"].as_array().unwrap().iter().find(|m| m["material"] == name).unwrap().clone()
    };
    let head = row("MI_Face_Skin_Baked_LOD0");
    assert_eq!(head["part"], "head");
    assert_eq!(head["maps"]["color"], "Aria/Textures/T_Head_Basecolor.png");
    assert_eq!(head["maps"]["normal"], "Aria/Textures/T_Head_Normal.png");
    assert_eq!(head["maps"]["occlusion"], "Aria/Textures/T_Head_Cavity.png");
    assert_eq!(head["textureEdge"], 1024);
    assert_eq!(row("MI_Body_Baked")["maps"]["color"], "Aria/Textures/T_Body_Basecolor.png");
    assert_eq!(row("MI_EyeL_Baked")["part"], "eye");
    assert_eq!(row("MI_Eyelashes_Baked")["maps"]["alpha"], "Aria/Textures/T_Eyelashes_Coverage.png");
    assert_eq!(row("MI_Hair_Cards")["maps"]["alpha"], "Aria/Textures/T_Hair_Cards_Coverage.png");
    // What has no counterpart is listed, not silently lost.
    for needle in [
        "eyeshell sections",
        "eyeEdge sections",
        "saliva sections",
        "strand groom Aria/Grooms/Hair_S_Bob.abc",
        "Aria/head.dna",
        "packed specular maps",
        "scatter maps",
        "animated wrinkle",
        "underwear variants",
        "hair card attribute maps",
    ] {
        assert!(mentions(&report["dropped"], needle), "{needle}");
    }
    assert!(mentions(&report["mapped"], "material MI_Teeth_Baked as teeth with the clearcoat family"));
    assert!(!mentions(&report["mapped"], "MI_Saliva_Baked"));
    for needle in ["refracts through the cornea", "scatter profile", "one colour from metahuman.hairColor"] {
        assert!(mentions(&report["approximated"], needle), "{needle}");
    }
    assert_eq!(report["licence"]["terms"][0], LICENCE_URL);
}

#[test]
fn material_choices_can_be_overridden() {
    let settings = json!({
        "metahuman":{"overlays":true,"hairColor":"#c08040","hair":"cards"},
        "materials":{"MI_Teeth_Baked":{"shading":{"family":"fabric","weight":0.5}}}
    });
    let package = cook(standard(), settings).unwrap();
    let report = &package.report["metahuman"];
    assert_eq!(
        texts(&report["pieces"]),
        ["body", "head", "unplanned", "eye", "eye", "eyeshell", "eyelashes", "eyeEdge", "saliva", "cartilage", "hairCards"]
    );
    let pieces = &package.imported.model.pieces;
    assert_eq!(pieces[2].material.shading.unwrap().family, Family::Fabric);
    for part in ["eyeshell", "eyeEdge", "saliva"] {
        let m = &pieces[part_index(&package, part)].material;
        assert!(m.blend && m.shading.unwrap().family == Family::Glass, "{part}");
    }
    assert!(!mentions(&report["dropped"], "eyeshell sections"));
    let tint = art::linear(art::to_rgb("#c08040")).to_array();
    assert_eq!(pieces[part_index(&package, "hairCards")].material.color[..3], tint);
    let teeth = report["materials"].as_array().unwrap().iter().find(|m| m["material"] == "MI_Teeth_Baked").unwrap();
    assert_eq!(teeth["planned"], false);

    // Without coverage maps eyelashes are dropped and hair cards warn.
    let mut files = Fixture::default().files();
    files.retain(|path, _| !path.contains("Coverage"));
    let bare = cook(&fixture::pack(&files), json!({})).unwrap();
    let report = &bare.report["metahuman"];
    assert!(!texts(&report["pieces"]).contains(&"eyelashes"));
    assert!(mentions(&report["dropped"], "eyelashes. No coverage texture matched"));
    assert!(mentions(&report["approximated"], "hair cards have no coverage texture"));

    let bald = cook(standard(), json!({"metahuman":{"hair":"none"}})).unwrap();
    assert!(!texts(&bald.report["metahuman"]["pieces"]).contains(&"hairCards"));
    assert_eq!(bald.report["metahuman"]["files"]["read"].as_array().unwrap().len(), 2);
}

#[test]
fn a_pose_clip_bakes_into_standard_face_shapes() {
    let package = cook(standard(), json!({})).unwrap();
    let report = &package.report["metahuman"];
    let rig = &package.imported.model.rig;
    let node = face_node(&package);
    assert_eq!(rig.nodes[node].name, format!("SKM_{NAME}_FaceMesh_LOD0"));
    // 51 of the 52 poses move the fixture. The corrective shapes of the
    // source are not read at all, and the pose clip is consumed.
    let targets = rig.morphs[&node].iter().map(|t| t.name.as_str()).collect::<Vec<_>>();
    assert_eq!(targets.len(), 51);
    assert!(targets.iter().all(|t| face::ARKIT.contains(t)));
    assert_eq!(report["face"]["poses"]["emptyPoses"], json!(["tongueOut"]));
    assert_eq!(report["face"]["missingStandardShapes"], json!(["tongueOut"]));
    assert_eq!(report["face"]["shapes"], json!({"source":CORRECTIVES,"standard":0,"correctives":CORRECTIVES,"read":0}));
    assert!(mentions(&report["dropped"], "669 corrective blend shapes"));
    assert!(rig.clip_index(POSE_CLIP).is_none());
    assert!(report["face"]["jawClip"].is_null());
    // Opening the jaw lowers the chin and the lower teeth, and leaves the
    // body where it was.
    let open = with_shape(&package, node, "jawOpen", 1.);
    let still = rest(&package);
    let (reach, direction) = movement(&package, part_index(&package, "head"), &still, &open);
    assert!(reach > 0.01 && direction.y < -0.005, "{reach} {direction}");
    let (teeth, lowered) = movement(&package, part_index(&package, "teeth"), &still, &open);
    assert!(teeth > 0.003 && lowered.y < 0., "{teeth} {lowered}");
    assert_eq!(movement(&package, part_index(&package, "body"), &still, &open).0, 0.);
    // A look pose turns one eye only.
    let look = with_shape(&package, node, "eyeLookOutLeft", 1.);
    let eyes = (0..package.imported.model.pieces.len())
        .filter(|&i| texts(&report["pieces"])[i] == "eye")
        .map(|i| movement(&package, i, &still, &look).0)
        .collect::<Vec<_>>();
    assert!(eyes.iter().any(|d| *d > 0.001) && eyes.iter().any(|d| *d == 0.), "{eyes:?}");
    // Expression groups and plugin bindings refer to targets that exist.
    let groups = report["profile"]["expressions"].as_object().unwrap();
    for name in ["blink", "smile", "frown", "jawOpen", "browRaise", "mouthFunnel", "eyeSquintLeft"] {
        assert!(groups.contains_key(name), "{name}");
    }
    assert_eq!(groups["blink"].as_array().unwrap().len(), 2);
    for row in groups.values().flat_map(|g| g.as_array().unwrap()) {
        let at = rig.node_index(row["node"].as_str().unwrap()).unwrap();
        assert!(rig.morph_index(at, row["target"].as_str().unwrap()).is_some());
    }
    let bindings = report["characterAnimation"]["face"].as_array().unwrap();
    for (group, index, target) in [("mouth", 0, "jawOpen"), ("expression", 0, "mouthSmileLeft"), ("eyes", 1, "eyeBlinkRight")] {
        assert!(
            bindings.iter().any(|b| b["group"] == group && b["index"] == index && b["target"] == target),
            "{group} {index} {target}"
        );
    }
    assert_eq!(report["characterAnimation"]["eyes"]["left"], names::EYE_LEFT);
}

#[test]
fn baked_shapes_match_the_pose_clip_they_came_from() {
    // Keeping the clip keeps its joints, so the same package can be posed
    // both ways and compared.
    let settings = json!({"metahuman":{"poses":{"clip":POSE_CLIP,"keep":true}},"coarseTriangles":20000});
    let package = cook(standard(), settings).unwrap();
    let a = &package.imported;
    let rig = &a.model.rig;
    let clip = rig.clip_index(POSE_CLIP).unwrap();
    let node = face_node(&package);
    let head = part_index(&package, "head");
    let still = rest(&package);
    for name in ["jawOpen", "mouthSmileLeft", "browInnerUp", "eyeBlinkRight"] {
        let frame = face::ARKIT.iter().position(|n| *n == name).unwrap() + 1;
        let mut posed = Pose::default();
        rig.sample(&a.stream.keys, Some(clip), frame as f32 / 30., false, &mut posed);
        // The clip does not drive shape weights.
        assert!(posed.weights(Some(node)).iter().all(|w| *w == 0.));
        let shaped = with_shape(&package, node, name, 1.);
        let (by_joints, by_shape) = (surface(&package, head, &posed), surface(&package, head, &shaped));
        let reach = movement(&package, head, &still, &posed).0;
        let error = by_joints.iter().map(|(v, p)| p.distance(by_shape[v])).fold(0f32, f32::max);
        assert!(reach > 0.002, "{name} moves {reach}");
        assert!(error < 2e-4 && error < reach * 0.05, "{name}: {error} of {reach}");
    }
}

#[test]
fn standard_shapes_in_the_file_are_used_and_correctives_are_not() {
    let zip = Fixture { poses: false, named_shapes: true, ..Default::default() }.zip();
    let package = cook(&zip, json!({})).unwrap();
    let report = &package.report["metahuman"];
    let rig = &package.imported.model.rig;
    let node = face_node(&package);
    let targets = rig.morphs[&node].iter().map(|t| t.name.as_str()).collect::<Vec<_>>();
    assert_eq!(
        targets,
        ["jawOpen", "eyeBlinkLeft", "eyeBlink_R", "CTRL_expressions_mouthSmileLeft", "mouthSmileRight", "browInnerUp"]
    );
    assert_eq!(report["face"]["shapes"]["standard"], 6);
    assert_eq!(report["face"]["shapes"]["read"], 6);
    assert!(report["face"]["poses"].is_null() && report["face"]["jawClip"].is_null());
    let groups = &report["profile"]["expressions"];
    assert_eq!(groups["blink"], json!([
        {"node":rig.nodes[node].name,"target":"eyeBlinkLeft","weight":1.0},
        {"node":rig.nodes[node].name,"target":"eyeBlink_R","weight":1.0}]));
    assert_eq!(groups["smile"][0]["target"], "CTRL_expressions_mouthSmileLeft");
    assert_eq!(report["face"]["missingStandardShapes"].as_array().unwrap().len(), 46);
    let open = with_shape(&package, node, "jawOpen", 1.);
    let (reach, direction) = movement(&package, part_index(&package, "head"), &rest(&package), &open);
    assert!((reach - 0.015).abs() < 0.001 && direction.y < 0., "{reach} {direction}");

    // All shapes on request, up to the per-mesh limit.
    let all = cook(&zip, json!({"metahuman":{"shapes":"all"}})).unwrap();
    let rig = &all.imported.model.rig;
    assert_eq!(rig.morphs[&face_node(&all)].len(), MAX_MORPH_TARGETS);
    assert!(mentions(&all.report["metahuman"]["dropped"], "beyond the limit of 256 per mesh"));
    let none = cook(&zip, json!({"metahuman":{"shapes":"none"}})).unwrap();
    assert!(none.imported.model.rig.morphs.is_empty());
}

#[test]
fn a_joints_only_export_still_opens_its_jaw() {
    let zip = Fixture { poses: false, ..Default::default() }.zip();
    let package = cook(&zip, json!({})).unwrap();
    let report = &package.report["metahuman"];
    let a = &package.imported;
    let rig = &a.model.rig;
    assert!(rig.morphs.is_empty());
    assert_eq!(report["face"]["jawClip"], JAW_CLIP);
    assert_eq!(report["profile"]["expressions"], json!({}));
    assert!(mentions(&report["dropped"], "facial expressions other than the jaw"));
    assert!(mentions(&report["approximated"], "no jaw-open shape"));
    let clip = rig.clip_index(JAW_CLIP).unwrap();
    let mut open = Pose::default();
    rig.sample(&a.stream.keys, Some(clip), 0., false, &mut open);
    let still = rest(&package);
    let (reach, direction) = movement(&package, part_index(&package, "teeth"), &still, &open);
    assert!(reach > 0.003 && direction.y < 0., "{reach} {direction}");
    assert_eq!(movement(&package, part_index(&package, "body"), &still, &open).0, 0.);
    let off = cook(&zip, json!({"metahuman":{"jawClip":false}})).unwrap();
    assert!(off.imported.model.rig.clip_index(JAW_CLIP).is_none());
    assert!(mentions(&off.report["metahuman"]["dropped"], "facial expressions. The export has no"));
}

#[test]
fn an_oversized_import_is_reduced_in_recorded_steps() {
    // Noise does not compress, so 1K skin maps overrun a small budget.
    let zip = Fixture { skin_edge: 1024, ..Default::default() }.zip();
    let roomy = cook(&zip, json!({})).unwrap();
    let whole = &roomy.report["metahuman"]["budget"];
    assert_eq!(whole["steps"], json!([]));
    assert_eq!((&whole["headTextureEdge"], &whole["bodyTextureEdge"]), (&json!(1024), &json!(1024)));
    let bytes = whole["bytes"].as_u64().unwrap();
    let limit = bytes as f64 / (1024. * 1024.) * 0.55;
    let tight = cook(&zip, json!({"metahuman":{"budgetMiB":limit}})).unwrap();
    let budget = &tight.report["metahuman"]["budget"];
    let steps = budget["steps"].as_array().unwrap();
    assert!(!steps.is_empty());
    assert_eq!(steps[0]["change"], "head textures to 512 pixels");
    println!("budget: {bytes} bytes whole, {budget}");
    assert_eq!(steps[0]["bytes"], bytes);
    assert!(budget["bytes"].as_u64().unwrap() <= budget["limitBytes"].as_u64().unwrap());
    assert_eq!(tight.encode().unwrap().len() as u64, budget["bytes"].as_u64().unwrap());
    assert!(mentions(&tight.report["metahuman"]["approximated"], "reductions to fit"));
    // Textures give way before geometry does.
    let first_geometry = steps.iter().position(|s| s["change"].as_str().unwrap().starts_with("triangles"));
    let last_texture = steps.iter().rposition(|s| s["change"].as_str().unwrap().contains("textures"));
    if let (Some(g), Some(t)) = (first_geometry, last_texture) {
        assert!(t < g);
    }
    let error = cook(&zip, json!({"metahuman":{"budgetMiB":0.05}})).err().unwrap().to_string();
    assert!(error.contains("over the") && error.contains("byte budget"), "{error}");
}

fn gltf_character() -> Vec<u8> {
    // A converter's output in miniature: one skin, DNA mesh names, no shapes.
    let joints = [
        "root", "pelvis", "spine_01", "head", "FACIAL_C_FacialRoot", "FACIAL_C_Jaw", "FACIAL_L_Eye",
        "FACIAL_R_Eye", "FACIAL_C_TeethUpper", "FACIAL_C_TeethLower", "FACIAL_L_Brow1", "FACIAL_R_Brow1",
    ];
    let parents = [None, Some(0), Some(1), Some(2), Some(3), Some(4), Some(4), Some(4), Some(4), Some(5), Some(4), Some(4)];
    let heights = [0., 0.96, 1.04, 1.65, 1.68, 1.66, 1.72, 1.72, 1.65, 1.63, 1.75, 1.75];
    let mut data = vec![];
    let corners = [[-0.1f32, 1.6, 0.], [0.1, 1.6, 0.], [0., 1.8, 0.], [-0.1, 0.9, 0.], [0.1, 0.9, 0.], [0., 1.5, 0.]];
    for c in corners {
        for x in c {
            data.extend(x.to_le_bytes());
        }
    }
    for slot in [5u8, 5, 10, 1, 1, 2] {
        data.extend([slot, 0, 0, 0]);
    }
    for _ in 0..6 {
        for w in [1f32, 0., 0., 0.] {
            data.extend(w.to_le_bytes());
        }
    }
    for (i, _) in joints.iter().enumerate() {
        let m = Mat4::from_translation(Vec3::Y * heights[i]).inverse();
        for x in m.to_cols_array() {
            data.extend(x.to_le_bytes());
        }
    }
    for i in [0u16, 1, 2, 0, 1, 2] {
        data.extend(i.to_le_bytes());
    }
    let mut nodes = joints
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let above = parents[i].map_or(0., |p: usize| heights[p]);
            let children = (0..joints.len()).filter(|&c| parents[c] == Some(i)).collect::<Vec<_>>();
            let mut node = json!({"name":name,"translation":[0., heights[i] - above, 0.]});
            if !children.is_empty() {
                node["children"] = json!(children);
            }
            node
        })
        .collect::<Vec<_>>();
    nodes.push(json!({"name":"head_lod0_mesh","mesh":0,"skin":0}));
    nodes.push(json!({"name":"body_lod0_mesh","mesh":1,"skin":0}));
    let n = joints.len();
    let view = |offset: usize, length: usize| json!({"buffer":0,"byteOffset":offset,"byteLength":length});
    let attributes = json!({"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2});
    let doc = json!({
        "asset":{"version":"2.0"},
        "scene":0,
        "scenes":[{"nodes":[0, n, n + 1]}],
        "nodes":nodes,
        "skins":[{"joints":(0..n).collect::<Vec<_>>(),"inverseBindMatrices":3}],
        "materials":[{"name":"MI_Face_Skin_Baked_LOD0"},{"name":"MI_Body_Baked"}],
        "meshes":[
            {"name":"head_lod0_mesh","primitives":[{"attributes":attributes,"indices":4,"material":0}]},
            {"name":"body_lod0_mesh","primitives":[{"attributes":attributes,"indices":5,"material":1}]}
        ],
        "buffers":[{"byteLength":data.len()}],
        "bufferViews":[view(0, 72), view(72, 24), view(96, 96), view(192, n * 64), view(192 + n * 64, 12)],
        "accessors":[
            {"bufferView":0,"componentType":5126,"count":6,"type":"VEC3","min":[-0.1,0.9,0.],"max":[0.1,1.8,0.]},
            {"bufferView":1,"componentType":5121,"count":6,"type":"VEC4"},
            {"bufferView":2,"componentType":5126,"count":6,"type":"VEC4"},
            {"bufferView":3,"componentType":5126,"count":n,"type":"MAT4"},
            {"bufferView":4,"componentType":5123,"count":3,"type":"SCALAR"},
            {"bufferView":4,"byteOffset":6,"componentType":5123,"count":3,"type":"SCALAR"}
        ]
    });
    let mut text = serde_json::to_vec(&doc).unwrap();
    text.resize(text.len().next_multiple_of(4), b' ');
    data.resize(data.len().next_multiple_of(4), 0);
    let mut out = b"glTF".to_vec();
    out.extend(2u32.to_le_bytes());
    out.extend(((28 + text.len() + data.len()) as u32).to_le_bytes());
    out.extend((text.len() as u32).to_le_bytes());
    out.extend(b"JSON");
    out.extend(text);
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(b"BIN\0");
    out.extend(data);
    out
}

#[test]
fn a_gltf_conversion_is_recognised_and_its_limits_reported() {
    let package = super::super::convert("Aria.glb", &gltf_character(), &json!({})).unwrap();
    let report = &package.report["metahuman"];
    assert_eq!(texts(&report["detected"]), ["8 FACIAL_ joints", "2 meshes named as in a MetaHuman DNA"]);
    assert_eq!(texts(&report["pieces"]), ["head", "body"]);
    assert_eq!(family(&package, "head"), Family::Skin);
    assert_eq!(family(&package, "body"), Family::Skin);
    let rig = &package.imported.model.rig;
    assert!(rig.node_index(names::JAW).is_some() && rig.node_index("FACIAL_L_Brow1").is_none());
    assert_eq!(report["face"]["jawClip"], JAW_CLIP);
    assert!(mentions(&report["dropped"], "facial expressions other than the jaw"));
}

#[test]
fn the_import_works_through_asset_import_and_the_models_commands() {
    use super::super::prep;
    let root = Workspace::new();
    let dir = root.0.as_path();
    let mut p = crate::project::template("blank").unwrap();
    std::fs::write(dir.join("assets/aria.zip"), standard()).unwrap();
    let imported = crate::assets::import(
        dir,
        &mut p,
        &json!({"id":"aria","path":"assets/aria.zip","author":"PsychoEngine tests",
            "license":"Synthetic fixture","distribute":false,"settings":{}}),
    )
    .unwrap();
    let report = &imported["report"]["metahuman"];
    assert_eq!(report["version"], 1);
    assert_eq!(p.assets["aria"].format, "model");
    assert_eq!(p.assets["aria"].settings["report"]["metahuman"]["skeleton"]["mergedJoints"], 10);
    assert!(p.assets["aria"].bytes <= 24 * 1024 * 1024);

    // A donor on the engine's own humanoid rig carries the locomotion set.
    let block = |size: [f32; 3], at: [f32; 3]| json!({"kind":"box","size":size,"translation":at,"bevel":0.02});
    let mut parts = vec![block([0.42, 0.68, 0.28], [0., 1.19, 0.]), block([0.32, 0.42, 0.29], [0., 1.68, 0.])];
    for side in [-1., 1.] {
        parts.push(block([0.17, 0.95, 0.18], [side * 0.136, 0.475, 0.]));
        parts.push(block([0.78, 0.15, 0.17], [side * 0.55, 1.45, 0.]));
    }
    let swing = |a: f32| Quat::from_rotation_x(a).to_array();
    let stride = |name: &str, sign: f32| {
        json!({"node":name,"path":"rotation","times":[0., 0.25, 0.5, 0.75, 1.],
            "values":[swing(0.), swing(0.5 * sign), swing(0.), swing(-0.5 * sign), swing(0.)]})
    };
    let donor = json!({
        "id":"donor","geometry":{"parts":parts},"author":"PsychoEngine tests","license":"Synthetic fixture","distribute":false,
        "settings":{"rig":{"type":"humanoid","testPose":false},"coarseTriangles":150,
            "animations":[
                {"name":"idle","channels":[{"node":"chest","path":"rotation","times":[0., 1., 2.],
                    "values":[swing(0.), swing(0.03), swing(0.)]}]},
                {"name":"walk","channels":[stride("thigh_l", 1.), stride("thigh_r", -1.),
                    stride("upperarm_l", -0.6), stride("upperarm_r", 0.6)]}
            ]}
    });
    prep::prepare(dir, &mut p, &donor).unwrap();
    let prepared = prep::prepare(
        dir,
        &mut p,
        &json!({"id":"hero","source":"aria","settings":{
            "retarget":{"source":"donor"},
            "locomotion":{"clips":{"idle":{"kind":"idle"},"walk":{"kind":"cycle","velocity":[0, 1.2]}}}}}),
    )
    .unwrap();
    let retarget = &prepared["report"]["preparation"]["retarget"];
    let pairs = serde_json::to_string(&retarget["mapping"]).unwrap();
    for name in ["pelvis", "thigh_l", "calf_r", "foot_l", "upperarm_r", "hand_l", "head"] {
        assert!(pairs.contains(name), "{name} in {pairs}");
    }
    let index = &prepared["report"]["locomotion"];
    assert!(index.is_object(), "{}", prepared["report"]);
    let hero = Package::for_asset(&p.assets["hero"], &crate::assets::bytes(dir, &p.assets["hero"]).unwrap()).unwrap();
    let rig = &hero.imported.model.rig;
    let walk = rig.clip_index("walk").expect("retargeted walk clip");
    assert!(rig.clip_index("idle").is_some());
    let mut posed = Pose::default();
    rig.sample(&hero.imported.stream.keys, Some(walk), 0.25, false, &mut posed);
    let still = rest(&hero);
    let foot = |name: &str, pose: &Pose| pose.world[rig.node_index(name).unwrap()].w_axis.truncate();
    let (left, right) = (foot("foot_l", &posed) - foot("foot_l", &still), foot("foot_r", &posed) - foot("foot_r", &still));
    assert!(left.length() > 0.1 && right.length() > 0.1, "{left} {right}");
    assert!(left.dot(right) < 0., "feet swing in opposite directions: {left} {right}");
    // The face survives preparation: shapes, jaw and eye joints.
    assert_eq!(rig.morphs.values().next().unwrap().len(), 51);
    assert!(rig.node_index(names::JAW).is_some());

    // The profile from the import report makes a character whose named
    // expressions pose the face.
    let assembled = prep::character::assemble(
        dir,
        &mut p,
        &json!({"id":"hero-actor","source":"hero","profile":report["profile"]}),
    )
    .unwrap();
    assert!(assembled.is_object());
    let posed = prep::character::character(
        dir,
        &p,
        "rev",
        &json!({"id":"hero-actor","table":"controls","action":"walk","seconds":0.25,
            "expressions":{"smile":1.0,"jawOpen":0.5,"blink":1.0}}),
    )
    .unwrap();
    assert_eq!(posed["pose"]["layers"], 3, "{posed}");
    let morphs = prep::inspect(
        dir,
        &p,
        "rev",
        "models.pose",
        &json!({"id":"hero-actor","table":"morphs","clip":"walk","seconds":0.25,
            "animation":posed["pose"]["animation"],"limit":64}),
    )
    .unwrap();
    let weight = |name: &str| {
        morphs["rows"].as_array().unwrap().iter().find(|r| r["target"] == name || r["name"] == name)
            .unwrap_or_else(|| panic!("no {name} in {morphs}"))["weight"].as_f64().unwrap()
    };
    assert!((weight("mouthSmileLeft") - 1.).abs() < 1e-6 && (weight("mouthSmileRight") - 1.).abs() < 1e-6);
    assert!((weight("jawOpen") - 0.5).abs() < 1e-6);
    assert!((weight("eyeBlinkLeft") - 1.).abs() < 1e-6 && weight("mouthFrownLeft").abs() < 1e-6);
    assert!(prep::character::character(dir, &p, "rev", &json!({"id":"hero-actor","expressions":{"snarl":1.0}})).is_err());
}

fn synthetic_dna_builder() -> dna::synthetic::Builder {
    // Raw controls:
    // 0: CTRL_expressions_jawOpen -> normalized "jawOpen"
    // 1: CTRL_expressions_mouthSmileL -> normalized "mouthSmileLeft"
    // 2: CTRL_expressions_eyeBlinkL -> normalized "eyeBlinkLeft"
    // PSD column 3 = raw[1] * raw[2] (mouthSmileLeft * eyeBlinkLeft)
    dna::synthetic::Builder {
        name: "AriaFace".into(),
        translation_unit: 0, // cm -> m
        rotation_unit: 0,    // deg -> rad
        lod_count: 8,
        gui_controls: vec!["CTRL_L_mouth_smile.ty".into()],
        raw_controls: vec![
            "CTRL_expressions_jawOpen".into(),
            "CTRL_expressions_mouthSmileL".into(),
            "CTRL_expressions_eyeBlinkL".into(),
        ],
        joints: vec![names::JAW.into(), "FACIAL_L_LipCorner".into()],
        blend_shapes: vec![
            "head_lod0_mesh__jaw_open".into(),
            "head_lod0_mesh__c7_BraiseIn_Bdown__browInnerRaise_L".into(),
        ],
        // GUI[0] (0..1) -> Raw[1] (mouthSmileLeft) with slope 1, cut 0
        conditionals: vec![(0, 1, 0., 1., 1., 0.)],
        psd_count: 1,
        // PSD row 3 = raw[1] * raw[2]
        psds: vec![(3, 1, 1.), (3, 2, 1.)],
        // Joint group: jawOpen (input 0) translates FACIAL_C_Jaw by (0, -1.0 cm, 0)
        // and rotates rx = -20 deg.
        // Output attr IDs for joint 0: ty = 1, rx = 3.
        joint_groups: vec![(
            vec![0],
            vec![1, 3],
            vec![-1.0, -20.0],
            vec![0],
        )],
        // Raw[0] -> head_lod0_mesh__jaw_open (0)
        // PSD[3] -> head_lod0_mesh__c7_BraiseIn_Bdown__browInnerRaise_L (1)
        blend_channels: vec![(0, 0), (3, 1)],
    }
}

#[test]
fn dna_compiler_reads_v21_and_v22_and_evaluates_corrective_expressions_end_to_end() {
    let builder = synthetic_dna_builder();
    let v21 = builder.encode_v21();
    let v22 = builder.encode_v22();

    // Direct compilation matches identically between v2.1 and v2.2 binary layouts.
    let c21 = dna::CompiledDna::compile("Aria/head.dna", &v21).unwrap();
    let c22 = dna::CompiledDna::compile("Aria/head.dna", &v22).unwrap();
    assert_eq!(c21.version, "2.1");
    assert_eq!(c22.version, "2.2");
    assert_eq!(c21.conditionals, c22.conditionals);
    assert_eq!(c21.raw_rules, c22.raw_rules);
    assert_eq!(c21.psd_rules, c22.psd_rules);
    assert_eq!(c21.referenced_shapes, c22.referenced_shapes);
    assert_eq!(c21.referenced_joints, c22.referenced_joints);

    // End-to-end MetaHuman ZIP import with real binary `.dna` (v2.2).
    let mut files = Fixture {
        poses: false,
        named_shapes: true,
        ..Default::default()
    }
    .files();
    files.insert("Aria/head.dna".into(), v22);
    let package = cook(&fixture::pack(&files), json!({})).unwrap();
    let report = &package.report["metahuman"];
    assert!(!mentions(&report["dropped"], "Aria/head.dna"));
    assert!(mentions(&report["mapped"], "DNA Aria/head.dna (v2.2): compiled 3 expression rules"));
    let dna_rep = &report["face"]["dna"][0];
    assert_eq!(dna_rep["compiledRules"], 3);
    assert_eq!(dna_rep["conditionalRules"], 1);
    assert_eq!(dna_rep["rawRules"], 1);
    assert_eq!(dna_rep["psdRules"], 1);
    assert_eq!(dna_rep["morphDrives"], 2);
    assert_eq!(dna_rep["jointDrives"], 1);

    // Survives binary package encode/read round-trip intact.
    let encoded = package.encode().unwrap();
    let decoded = Package::read(&encoded).unwrap();
    let rig = &decoded.imported.model.rig;
    assert_eq!(rig.expressions.len(), 3);
    rig.validate(&decoded.imported.stream.keys).unwrap();

    // Both DNA-referenced corrective morphs were retained automatically under shapes="auto".
    let node = face_node(&decoded);
    let jaw_corr = rig.morph_index(node, "head_lod0_mesh__jaw_open").expect("DNA jaw corrective kept");
    let psd_corr = rig
        .morph_index(node, "head_lod0_mesh__c7_BraiseIn_Bdown__browInnerRaise_L")
        .expect("DNA PSD corrective kept");
    let jaw_idx = rig.node_index(names::JAW).unwrap();
    let jaw_parent = rig.nodes[jaw_idx].parent.unwrap();
    let rest_pose = rest(&decoded);
    let (_, rest_jaw_q, rest_jaw_t) =
        (rest_pose.world[jaw_parent].inverse() * rest_pose.world[jaw_idx])
            .to_scale_rotation_translation();

    // Drive GUI slider CTRL_L_mouth_smile.ty = 0.8 + morph eyeBlinkLeft = 0.5 + raw jawOpen = 0.5.
    let mut controls = BTreeMap::new();
    controls.insert("CTRL_L_mouth_smile.ty".into(), 0.8);
    controls.insert("jawOpen".into(), 0.5);
    let anim = world::visual::Animation {
        morphs: vec![world::visual::MorphControl {
            node: rig.nodes[node].name.clone(),
            target: "eyeBlinkLeft".into(),
            weight: 0.5,
            mix: 1.,
        }],
        expressions: Some(Box::new(world::visual::evaluator::Expressions {
            controls,
            rules: vec![],
            use_rig: true,
        })),
        ..Default::default()
    };
    let mut posed = Pose::default();
    let stats = rig.controlled(
        &decoded.imported.stream.keys,
        world::visual::evaluator::Playback {
            clip: None,
            seconds: 0.,
            speed: 1.,
            looping: true,
            animation: Some(&anim),
            model: Mat4::IDENTITY,
        },
        &mut posed,
    );
    assert_eq!(stats.unresolved, 0);
    assert_eq!(stats.expressions, 3); // 2 morph drives + 1 joint drive
    let w = posed.weights(Some(node));
    assert!((w[jaw_corr] - 0.5).abs() < 1e-5, "jaw corrective {}", w[jaw_corr]);
    assert!((w[psd_corr] - 0.4).abs() < 1e-5, "PSD smile*blink corrective {}", w[psd_corr]);

    // Verify arc-preserving jaw rotation (-10 deg around X) and cm->m translation (-0.005 m Y).
    let expected_q = (rest_jaw_q * Quat::from_rotation_x((-10.0f32).to_radians())).normalize();
    let (_, actual_q, actual_t) = (posed.world[jaw_parent].inverse() * posed.world[jaw_idx])
        .to_scale_rotation_translation();
    assert!(
        actual_q.angle_between(expected_q) < 1e-4,
        "jaw rot angle diff {}",
        actual_q.angle_between(expected_q)
    );
    assert!(
        actual_t.distance(rest_jaw_t + Vec3::new(0., -0.005, 0.)) < 1e-5,
        "jaw translation {actual_t:?} vs rest {rest_jaw_t:?}"
    );

    // Malformed binary `.dna` inputs are rejected with clear errors.
    for (label, bad) in [
        ("truncated", v21[..16].to_vec()),
        ("missing AND", v21[..v21.len() - 3].to_vec()),
        ("bad version", {
            let mut b = v21.clone();
            b[5] = 0;
            b[6] = 99;
            b
        }),
        ("oob section", {
            let mut b = builder.encode_v22();
            let last = b.len() - 4;
            b[19..23].copy_from_slice(&(u32::MAX / 2).to_be_bytes());
            let _ = last;
            b
        }),
    ] {
        assert!(
            dna::CompiledDna::compile("bad.dna", &bad).is_err(),
            "malformed DNA ({label}) was unexpectedly accepted"
        );
    }
}
