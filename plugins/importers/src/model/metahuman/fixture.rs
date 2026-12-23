//! A synthetic export shaped like a MetaHuman. No Epic asset is involved:
//! every mesh is a set of boxes. What it copies is the structure that the
//! importer depends on, taken from Epic's public documentation:
//!
//! * body and face as separate FBX files that repeat the spine, neck and
//!   head joints, in centimetres with Z up;
//! * four body and eight face levels of detail below FBX LOD groups;
//! * 713 `FACIAL_` joints and up to eight skin influences at face LOD0;
//! * 669 corrective blend shapes named `head_lod0_mesh__...` on LOD0 only;
//! * one face mesh per level with a material section per part, and the
//!   section list shrinking with the level as in the DNA;
//! * baked material instance names (`MI_Face_Skin_Baked_LOD0`,
//!   `MI_EyeL_Baked`, `MI_Teeth_Baked`, `MI_Body_Baked`);
//! * hair cards, a strand groom file, a DNA file and loose textures.
//!
//! The names of the eyelash, occlusion, lacrimal, saliva, cartilage and hair
//! materials, the texture file names and the LOD group layout are guesses.
//! Epic's public pages do not state them.
use super::fbx_writer::{Document, Mesh};
use super::face::ARKIT;
use glam::{Mat4, Vec3};
use image::ImageEncoder;
use std::collections::BTreeMap;
use std::io::{Cursor, Write};

pub(crate) const NAME: &str = "Aria";
pub(crate) const POSE_CLIP: &str = "AS_Aria_ARKit_Poses";
pub(crate) const FACE_JOINTS: [usize; 8] = [713, 529, 397, 283, 84, 70, 41, 26];
pub(crate) const CORRECTIVES: usize = 669;

struct Skeleton {
    names: Vec<String>,
    ids: Vec<i64>,
    world: Vec<Mat4>,
    local: Vec<[f32; 3]>,
    index: BTreeMap<String, usize>,
}
impl Skeleton {
    fn new() -> Self {
        Self {
            names: vec![],
            ids: vec![],
            world: vec![],
            local: vec![],
            index: BTreeMap::new(),
        }
    }
    /// `at` is the joint's position in the scene, in centimetres.
    fn add(&mut self, doc: &mut Document, name: &str, parent: Option<&str>, at: [f32; 3]) -> usize {
        self.add_turned(doc, name, parent, at, [0.; 3])
    }
    fn add_turned(
        &mut self,
        doc: &mut Document,
        name: &str,
        parent: Option<&str>,
        at: [f32; 3],
        pre: [f32; 3],
    ) -> usize {
        let p = parent.map(|n| self.index[n]);
        let above = p.map_or(Mat4::IDENTITY, |i| self.world[i]);
        let local = above.inverse().transform_point3(Vec3::from_array(at));
        let turn = Mat4::from_rotation_z(pre[2].to_radians())
            * Mat4::from_rotation_y(pre[1].to_radians())
            * Mat4::from_rotation_x(pre[0].to_radians());
        let id = doc.joint(name, p.map_or(0, |i| self.ids[i]), local.to_array(), pre);
        self.names.push(name.into());
        self.ids.push(id);
        self.local.push(local.to_array());
        self.world.push(above * Mat4::from_translation(local) * turn);
        self.index.insert(name.into(), self.names.len() - 1);
        self.names.len() - 1
    }
    fn palette(&self, names: impl Iterator<Item = usize>) -> Vec<(i64, Mat4)> {
        names.map(|i| (self.ids[i], self.world[i])).collect()
    }
}

/// The spine, neck and head chain that both files repeat. The head joint is
/// turned like an Unreal Engine bone, so nothing may assume joint axes.
fn trunk(doc: &mut Document, s: &mut Skeleton) {
    s.add(doc, "root", None, [0., 0., 0.]);
    s.add(doc, "pelvis", Some("root"), [0., 0., 96.]);
    for (i, z) in [104., 112., 122., 132., 144.].into_iter().enumerate() {
        let parent = if i == 0 {
            "pelvis".to_string()
        } else {
            format!("spine_0{i}")
        };
        s.add(doc, &format!("spine_0{}", i + 1), Some(&parent), [0., 0., z]);
    }
    s.add(doc, "neck_01", Some("spine_05"), [0., 0., 154.]);
    s.add(doc, "neck_02", Some("neck_01"), [0., 0., 159.]);
    s.add_turned(doc, "head", Some("neck_02"), [0., 0., 165.], [90., 0., 0.]);
}

fn limbs(doc: &mut Document, s: &mut Skeleton) {
    for (side, x) in [("l", 1f32), ("r", -1.)] {
        let n = |stem: &str| format!("{stem}_{side}");
        s.add(doc, &n("clavicle"), Some("spine_05"), [3. * x, 0., 150.]);
        s.add(doc, &n("upperarm"), Some(&n("clavicle")), [18. * x, 0., 150.]);
        s.add(doc, &n("lowerarm"), Some(&n("upperarm")), [46. * x, 0., 150.]);
        s.add(doc, &n("hand"), Some(&n("lowerarm")), [72. * x, 0., 150.]);
        s.add(doc, &n("upperarm_twist_01"), Some(&n("upperarm")), [27. * x, 0., 150.]);
        s.add(doc, &n("upperarm_twist_02"), Some(&n("upperarm")), [36. * x, 0., 150.]);
        s.add(doc, &n("lowerarm_twist_01"), Some(&n("lowerarm")), [63. * x, 0., 150.]);
        s.add(doc, &n("lowerarm_twist_02"), Some(&n("lowerarm")), [55. * x, 0., 150.]);
        s.add(doc, &n("upperarm_correctiveRoot"), Some(&n("upperarm")), [18. * x, 0., 150.]);
        for (stem, d) in [("out", [0., 0., 4.]), ("fwd", [0., 4., 0.]), ("in", [0., 0., -4.]), ("bck", [0., -4., 0.])] {
            s.add(doc, &n(&format!("upperarm_{stem}")), Some(&n("upperarm_correctiveRoot")), [20. * x + d[0], d[1], 150. + d[2]]);
        }
        for stem in ["clavicle_out", "clavicle_scap", "clavicle_pec"] {
            s.add(doc, &n(stem), Some(&n("clavicle")), [10. * x, 0., 151.]);
        }
        s.add(doc, &n("spine_04_latissimus"), Some("spine_04"), [12. * x, -4., 134.]);
        for (f, finger) in ["thumb", "index", "middle", "ring", "pinky"].into_iter().enumerate() {
            let y = 4. - 2. * f as f32;
            let mut parent = n("hand");
            if finger != "thumb" {
                let meta = n(&format!("{finger}_metacarpal"));
                s.add(doc, &meta, Some(&parent), [75. * x, y, 150.]);
                parent = meta;
            }
            for k in 1..=3 {
                let joint = n(&format!("{finger}_0{k}"));
                s.add(doc, &joint, Some(&parent), [(77. + 3. * k as f32) * x, y, 150.]);
                parent = joint;
            }
        }
        s.add(doc, &n("thigh"), Some("pelvis"), [9. * x, 0., 92.]);
        s.add(doc, &n("calf"), Some(&n("thigh")), [9. * x, 0., 50.]);
        s.add(doc, &n("foot"), Some(&n("calf")), [9. * x, 0., 9.]);
        s.add(doc, &n("ball"), Some(&n("foot")), [9. * x, 14., 2.]);
        s.add(doc, &n("thigh_twist_01"), Some(&n("thigh")), [9. * x, 0., 78.]);
        s.add(doc, &n("thigh_twistCor_01"), Some(&n("thigh")), [9. * x, 0., 70.]);
        s.add(doc, &n("calf_twist_01"), Some(&n("calf")), [9. * x, 0., 36.]);
        s.add(doc, &n("calf_correctiveRoot"), Some(&n("calf")), [9. * x, 0., 50.]);
        s.add(doc, &n("calf_kneeBack"), Some(&n("calf_correctiveRoot")), [9. * x, -5., 50.]);
        s.add(doc, &n("ankle_fwd"), Some(&n("foot")), [9. * x, 4., 9.]);
        s.add(doc, &n("ankle_bck"), Some(&n("foot")), [9. * x, -4., 9.]);
        s.add(doc, &n("bigtoe_01"), Some(&n("ball")), [7. * x, 18., 2.]);
    }
    s.add(doc, "ik_foot_root", Some("root"), [0., 0., 0.]);
    s.add(doc, "ik_foot_l", Some("ik_foot_root"), [9., 0., 9.]);
    s.add(doc, "ik_foot_r", Some("ik_foot_root"), [-9., 0., 9.]);
    s.add(doc, "ik_hand_root", Some("root"), [0., 0., 0.]);
    s.add(doc, "ik_hand_gun", Some("ik_hand_root"), [-72., 0., 150.]);
    s.add(doc, "ik_hand_l", Some("ik_hand_gun"), [72., 0., 150.]);
    s.add(doc, "ik_hand_r", Some("ik_hand_gun"), [-72., 0., 150.]);
}

/// Weights by inverse distance to the nearest `count` of `joints`.
fn nearest(s: &Skeleton, joints: &[usize], count: usize, p: Vec3) -> Vec<(usize, f32)> {
    let mut rows = joints
        .iter()
        .enumerate()
        .map(|(slot, &j)| (slot, s.world[j].w_axis.truncate().distance(p)))
        .collect::<Vec<_>>();
    rows.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
    rows.truncate(count);
    let total = rows.iter().map(|r| 1. / (r.1 + 0.5)).sum::<f32>();
    rows.into_iter()
        .map(|(slot, d)| (slot, 1. / (d + 0.5) / total))
        .collect()
}

fn body() -> Vec<u8> {
    let mut doc = Document::new();
    let mut s = Skeleton::new();
    trunk(&mut doc, &mut s);
    limbs(&mut doc, &mut s);
    let all = (0..s.names.len()).collect::<Vec<_>>();
    let slot = |name: &str| s.index[name];
    let torso = ["pelvis", "spine_01", "spine_02", "spine_03", "spine_04", "spine_05", "neck_01", "neck_02"]
        .map(slot);
    let material = doc.material("MI_Body_Baked");
    let group = doc.group(&format!("SKM_{NAME}_BodyMesh"), 0, true);
    for (lod, n) in [8, 4, 2, 1].into_iter().enumerate() {
        let mut mesh = Mesh::default();
        // Eight influences along the trunk, as at body LOD0.
        mesh.add_box([0., 0., 126.], [34., 20., 64.], n, |p| {
            nearest(&s, &torso, if lod == 3 { 4 } else { 8 }, p)
                .into_iter()
                .map(|(i, w)| (torso[i], w))
                .collect()
        });
        for x in [1f32, -1.] {
            let side = if x > 0. { "l" } else { "r" };
            let one = |name: &str| vec![(slot(&format!("{name}_{side}")), 1.)];
            mesh.add_box([32. * x, 0., 150.], [28., 9., 9.], n, |_| one("upperarm"));
            mesh.add_box([59. * x, 0., 150.], [26., 8., 8.], n, |_| one("lowerarm"));
            mesh.add_box([79. * x, 0., 150.], [14., 8., 3.], n, |_| one("hand"));
            mesh.add_box([9. * x, 0., 72.], [15., 16., 44.], n, |_| one("thigh"));
            mesh.add_box([9. * x, 0., 30.], [12., 13., 40.], n, |_| one("calf"));
            mesh.add_box([9. * x, 6., 4.5], [10., 26., 9.], n, |p| {
                if p.y > 12. { one("ball") } else { one("foot") }
            });
        }
        doc.mesh(
            &format!("SKM_{NAME}_BodyMesh_LOD{lod}"),
            group,
            &mesh,
            &[material],
            &s.palette(all.iter().copied()),
        );
    }
    doc.finish()
}

const REGIONS: [&str; 12] = [
    "Brow", "Forehead", "EyelidUpper", "EyelidLower", "Cheek", "Nose", "LipUpper", "LipLower",
    "LipCorner", "Chin", "Jawline", "Temple",
];
/// Parts of the face mesh in section order, with the last level each has.
const SECTIONS: [(&str, &str, usize); 9] = [
    ("head", "MI_Face_Skin_Baked_LOD", 7),
    ("teeth", "MI_Teeth_Baked", 7),
    ("eyeLeft", "MI_EyeL_Baked", 7),
    ("eyeRight", "MI_EyeR_Baked", 7),
    ("eyeshell", "MI_EyeOcclusion_Baked", 4),
    ("eyelashes", "MI_Eyelashes_Baked", 3),
    ("eyeEdge", "MI_LacrimalFluid_Baked", 3),
    ("saliva", "MI_Saliva_Baked", 2),
    ("cartilage", "MI_Cartilage_Baked", 1),
];

fn face(poses: bool, named: bool) -> Vec<u8> {
    let mut doc = Document::new();
    let mut s = Skeleton::new();
    trunk(&mut doc, &mut s);
    let trunk_joints = s.names.len();
    s.add(&mut doc, "FACIAL_C_Neck1Root", Some("neck_01"), [0., 2., 155.]);
    s.add(&mut doc, "FACIAL_C_Neck2Root", Some("neck_02"), [0., 2., 160.]);
    s.add(&mut doc, "FACIAL_C_FacialRoot", Some("head"), [0., 2., 168.]);
    s.add(&mut doc, "FACIAL_C_Jaw", Some("FACIAL_C_FacialRoot"), [0., 1., 166.]);
    s.add(&mut doc, "FACIAL_L_Eye", Some("FACIAL_C_FacialRoot"), [3.2, 9., 172.]);
    s.add(&mut doc, "FACIAL_R_Eye", Some("FACIAL_C_FacialRoot"), [-3.2, 9., 172.]);
    s.add(&mut doc, "FACIAL_C_TeethUpper", Some("FACIAL_C_FacialRoot"), [0., 8., 165.]);
    s.add(&mut doc, "FACIAL_C_TeethLower", Some("FACIAL_C_Jaw"), [0., 8., 163.]);
    s.add(&mut doc, "FACIAL_C_LowerLipRotation", Some("FACIAL_C_Jaw"), [0., 10., 163.]);
    s.add(&mut doc, "FACIAL_C_Skull", Some("FACIAL_C_FacialRoot"), [0., 0., 178.]);
    for (side, x) in [("L", 1f32), ("R", -1.)] {
        s.add(&mut doc, &format!("FACIAL_{side}_EyeParallel"), Some(&format!("FACIAL_{side}_Eye")), [3.2 * x, 10., 172.]);
        s.add(&mut doc, &format!("FACIAL_{side}_Pupil"), Some(&format!("FACIAL_{side}_Eye")), [3.2 * x, 10.4, 172.]);
    }
    for k in 1..=4 {
        let parent = if k == 1 { "FACIAL_C_Jaw".to_string() } else { format!("FACIAL_C_Tongue{}", k - 1) };
        s.add(&mut doc, &format!("FACIAL_C_Tongue{k}"), Some(&parent), [0., 3. + 1.5 * k as f32, 164.]);
    }
    // Fill up to the documented LOD0 joint count with surface joints. Those
    // below the mouth hang from the jaw, as on the real rig.
    let mut k = 0usize;
    while s.names.len() - trunk_joints < FACE_JOINTS[0] {
        let region = k % REGIONS.len();
        let ring = k / (REGIONS.len() * 3);
        let lateral = ["L", "R", "C"][(k / REGIONS.len()) % 3];
        let x = match lateral {
            "L" => 1.5 + (ring % 6) as f32,
            "R" => -1.5 - (ring % 6) as f32,
            _ => ((ring % 6) as f32 - 2.5) * 0.4,
        };
        let z = 180. - 1.6 * region as f32 - 0.05 * ring as f32;
        let y = 12. - 0.02 * ring as f32;
        let low = matches!(REGIONS[region], "LipLower" | "Chin" | "Jawline");
        let parent = if low { "FACIAL_C_Jaw" } else { "FACIAL_C_FacialRoot" };
        s.add(&mut doc, &format!("FACIAL_{lateral}_{}{}", REGIONS[region], ring + 1), Some(parent), [x, y, z]);
        k += 1;
    }
    let group = doc.group(&format!("SKM_{NAME}_FaceMesh"), 0, true);
    // Surface joints among the three strongest of some head vertex at each
    // level. The importer keeps four influences, one of them the head.
    let mut strong = vec![std::collections::BTreeSet::new(); 8];
    for (lod, n) in [12u32, 8, 6, 4, 3, 2, 1, 1].into_iter().enumerate() {
        let facial = (trunk_joints..trunk_joints + FACE_JOINTS[lod]).collect::<Vec<_>>();
        let palette = (0..trunk_joints).chain(facial.iter().copied()).collect::<Vec<_>>();
        let slot_of = |joint: usize| palette.iter().position(|&j| j == joint).unwrap();
        let head = slot_of(s.index["head"]);
        let influences = [8, 8, 8, 6, 6, 6, 4, 4][lod];
        let mut mesh = Mesh::default();
        let mut ids = vec![];
        for (part, material, last) in SECTIONS {
            if lod > last {
                continue;
            }
            let before = mesh.triangles.len();
            let one = |name: &str| vec![(slot_of(s.index[name]), 1.)];
            match part {
                "head" => mesh.add_box([0., 2., 170.], [16., 20., 24.], n, |p| {
                    let near = nearest(&s, &facial, influences - 1, p);
                    strong[lod].extend(near.iter().take(3).map(|r| facial[r.0]));
                    let mut rows = near
                        .into_iter()
                        .map(|(i, w)| (slot_of(facial[i]), w * 0.7))
                        .collect::<Vec<_>>();
                    rows.push((head, 0.3));
                    rows
                }),
                "teeth" => {
                    mesh.add_box([0., 8., 165.6], [5., 2., 1.], n.min(2), |_| one("FACIAL_C_TeethUpper"));
                    mesh.add_box([0., 8., 164.2], [5., 2., 1.], n.min(2), |_| one("FACIAL_C_TeethLower"));
                }
                "eyeLeft" => mesh.add_box([3.2, 10., 172.], [2.4, 2.4, 2.4], n.min(3), |_| one("FACIAL_L_Eye")),
                "eyeRight" => mesh.add_box([-3.2, 10., 172.], [2.4, 2.4, 2.4], n.min(3), |_| one("FACIAL_R_Eye")),
                "eyeshell" => mesh.add_box([0., 11.3, 172.], [10., 0.2, 3.], 1, |_| one("FACIAL_C_FacialRoot")),
                "eyelashes" => mesh.add_box([0., 11.6, 173.4], [10., 0.6, 0.1], 1, |_| one("FACIAL_C_FacialRoot")),
                "eyeEdge" => mesh.add_box([0., 11.4, 171.], [10., 0.2, 0.3], 1, |_| one("FACIAL_C_FacialRoot")),
                "saliva" => mesh.add_box([0., 8., 165.], [5.2, 2.2, 0.2], 1, |_| one("FACIAL_C_Jaw")),
                _ => mesh.add_box([4.4, 11., 172.], [0.4, 0.4, 0.4], 1, |_| one("FACIAL_C_FacialRoot")),
            }
            let slot = ids.len() as u32;
            let label = if part == "head" { format!("{material}{lod}") } else { material.to_string() };
            ids.push(doc.material(&label));
            mesh.slots.extend(std::iter::repeat_n(slot, mesh.triangles.len() - before));
        }
        if lod == 0 && named {
            // Shapes a studio baked under the standard names, in three of
            // the spellings seen in exports. Head vertices come first.
            for (label, offset) in [
                ("jawOpen", [0., 0., -1.5]),
                ("eyeBlinkLeft", [0., 0.2, -0.4]),
                ("eyeBlink_R", [0., 0.2, -0.4]),
                ("CTRL_expressions_mouthSmileLeft", [0.6, 0., 0.5]),
                ("mouthSmileRight", [-0.6, 0., 0.5]),
                ("browInnerUp", [0., 0., 0.7]),
            ] {
                mesh.shapes.push((label.into(), (0..24).map(|v| (v, offset)).collect()));
            }
        }
        if lod == 0 {
            // Small sparse deltas: correctives only refine a joint pose.
            let bases = ["jaw_open", "brow_down_L", "brow_down_R", "mouth_cornerPull_left", "mouth_cornerPull_right", "eye_blink_L", "eye_blink_R"];
            for c in 0..CORRECTIVES {
                let label = if c < bases.len() {
                    format!("head_lod0_mesh__{}", bases[c])
                } else {
                    format!("head_lod0_mesh__c{c}_BraiseIn_Bdown__browInnerRaise_L")
                };
                let v = (c * 7 % 600) as u32;
                mesh.shapes.push((label, vec![(v, [0.02, 0.01, 0.03]), (v + 1, [0.01, 0.02, 0.])]));
            }
        }
        doc.mesh(
            &format!("SKM_{NAME}_FaceMesh_LOD{lod}"),
            group,
            &mesh,
            &ids,
            &s.palette(palette.iter().copied()),
        );
    }
    if poses {
        let frames = ARKIT.len() + 1;
        let layer = doc.stack(POSE_CLIP, (frames - 1) as f64 / 30.);
        let mut tracks = BTreeMap::<(String, &str), Vec<(usize, [f32; 3])>>::new();
        // Each surface pose moves a joint of its own that deforms the head
        // at the three finest levels. `tongueOut` moves nothing, as in the
        // reported Sequencer route.
        let mut free = strong[0]
            .iter()
            .filter(|j| strong[1].contains(j) && strong[2].contains(j))
            .map(|&j| s.names[j].clone())
            .filter(|n| n.ends_with(|c: char| c.is_ascii_digit()) && !n.contains("Tongue"))
            .collect::<Vec<_>>();
        for (k, name) in ARKIT.into_iter().enumerate() {
            let side = if name.ends_with("Left") { "L" } else { "R" };
            let (joint, property, value) = match name {
                "tongueOut" => continue,
                // The head joint's turn keeps local X as the lateral axis
                // and makes local Y the vertical one.
                "jawOpen" => ("FACIAL_C_Jaw".to_string(), "Lcl Rotation", [-20., 0., 0.]),
                n if n.starts_with("eyeLook") => {
                    let turn = if n.contains("Up") {
                        [-12., 0., 0.]
                    } else if n.contains("Down") {
                        [12., 0., 0.]
                    } else if n.contains("In") == (side == "L") {
                        [0., -14., 0.]
                    } else {
                        [0., 14., 0.]
                    };
                    (format!("FACIAL_{side}_Eye"), "Lcl Rotation", turn)
                }
                n => {
                    let lateral = if n.ends_with("Left") || n.ends_with("Right") { side } else { "C" };
                    let prefix = format!("FACIAL_{lateral}_");
                    let at = free
                        .iter()
                        .position(|j| j.starts_with(&prefix))
                        .expect("a free surface joint for every pose");
                    (free.remove(at), "Lcl Translation", [0.3, 0.9, if k % 2 == 0 { 0.8 } else { -0.8 }])
                }
            };
            tracks.entry((joint, property)).or_default().push((k + 1, value));
        }
        for ((joint, property), poses) in tracks {
            let i = s.index[&joint];
            let rest = if property == "Lcl Translation" { s.local[i] } else { [0.; 3] };
            let keys = (0..frames)
                .map(|f| {
                    let mut v = rest;
                    if let Some((_, d)) = poses.iter().find(|p| p.0 == f) {
                        for a in 0..3 {
                            v[a] += d[a];
                        }
                    }
                    (f as f64 / 30., v)
                })
                .collect::<Vec<_>>();
            doc.animate(layer, s.ids[i], property, &keys);
        }
    }
    doc.finish()
}
fn hair() -> Vec<u8> {
    let mut doc = Document::new();
    let mut s = Skeleton::new();
    trunk(&mut doc, &mut s);
    let all = (0..s.names.len()).collect::<Vec<_>>();
    let head = s.index["head"];
    let material = doc.material("MI_Hair_Cards");
    let group = doc.group("Hair_S_Bob_CardsMesh", 0, true);
    for (lod, n) in [4, 2, 1].into_iter().enumerate() {
        let mut mesh = Mesh::default();
        for k in 0..6 {
            let x = -7.5 + 3. * k as f32;
            mesh.add_box([x, -6., 172.], [2.6, 0.05, 20.], n, |_| vec![(head, 1.)]);
        }
        doc.mesh(
            &format!("Hair_S_Bob_CardsMesh_Group0_LOD{lod}"),
            group,
            &mesh,
            &[material],
            &s.palette(all.iter().copied()),
        );
    }
    doc.finish()
}

pub(crate) fn png(edge: u32, color: [u8; 4], noise: bool) -> Vec<u8> {
    let mut state = 0x9e37_79b9u32;
    let mut data = Vec::with_capacity((edge * edge * 4) as usize);
    for i in 0..edge * edge {
        let mut c = color;
        if noise {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let n = (state >> 24) as u8;
            c = [c[0] ^ n, c[1] ^ (n >> 1), c[2] ^ (n >> 2), c[3]];
        } else if color[3] < 255 && (i % edge) % 2 == 0 {
            c[3] = 255;
        }
        data.extend(c);
    }
    let mut out = vec![];
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(&data, edge, edge, image::ExtendedColorType::Rgba8)
        .unwrap();
    out
}

#[derive(Clone, Copy)]
pub(crate) struct Fixture {
    /// Include the baked ARKit pose clip in the face file.
    pub poses: bool,
    /// Edge of the head and body colour maps, filled with noise.
    pub skin_edge: u32,
    pub hair: bool,
    /// Add six blend shapes with standard names to the face at level 0.
    pub named_shapes: bool,
}
impl Default for Fixture {
    fn default() -> Self {
        Self {
            poses: true,
            skin_edge: 16,
            hair: true,
            named_shapes: false,
        }
    }
}
impl Fixture {
    pub fn files(self) -> BTreeMap<String, Vec<u8>> {
        let mut out = BTreeMap::new();
        let dir = format!("{NAME}/");
        out.insert(format!("{dir}SKM_{NAME}_BodyMesh.fbx"), body());
        out.insert(format!("{dir}SKM_{NAME}_FaceMesh.fbx"), face(self.poses, self.named_shapes));
        if self.hair {
            out.insert(format!("{dir}Hair_S_Bob_Cards.fbx"), hair());
            out.insert(format!("{dir}Grooms/Hair_S_Bob.abc"), b"synthetic strand groom".to_vec());
            out.insert(format!("{dir}Textures/T_Hair_Cards_Coverage.png"), png(8, [255, 255, 255, 0], false));
            out.insert(format!("{dir}Textures/T_Hair_Cards_Attribute.png"), png(8, [40, 90, 200, 255], false));
        }
        out.insert(format!("{dir}head.dna"), b"synthetic placeholder, not a DNA file".to_vec());
        out.insert(format!("{dir}ExportManifest.json"), b"{}".to_vec());
        let noisy = self.skin_edge > 16;
        for (file, edge, color, noise) in [
            ("T_Head_Basecolor", self.skin_edge, [196, 150, 128, 255], noisy),
            ("T_Head_Normal", self.skin_edge, [128, 128, 255, 255], noisy),
            ("T_Head_Cavity", 16, [230, 230, 230, 255], false),
            ("T_Head_SRMF", 16, [90, 120, 0, 255], false),
            ("T_Head_Scatter", 16, [200, 60, 40, 255], false),
            ("T_Head_Basecolor_Animated_Delta", 16, [128, 128, 128, 255], false),
            ("T_Head_Normal_LOD", 16, [128, 128, 255, 255], false),
            ("T_Body_Basecolor", self.skin_edge, [190, 146, 124, 255], noisy),
            ("T_Body_Normal", 16, [128, 128, 255, 255], false),
            ("T_Body_Underwear_Basecolor", 16, [30, 30, 30, 255], false),
            ("T_Teeth_Basecolor", 16, [236, 230, 214, 255], false),
            ("T_Teeth_Normal", 16, [128, 128, 255, 255], false),
            ("T_Eye_Basecolor", 16, [240, 240, 236, 255], false),
            ("T_Eyelashes_Coverage", 8, [20, 16, 12, 0], false),
        ] {
            out.insert(format!("{dir}Textures/{file}.png"), png(edge, color, noise));
        }
        out
    }
    pub fn zip(self) -> Vec<u8> {
        pack(&self.files())
    }
}
pub(crate) fn pack(files: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let config = zip::write::SimpleFileOptions::default();
    for (path, bytes) in files {
        zip.start_file(path.as_str(), config).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// Add a compact MetaHuman facial hierarchy (32 `FACIAL_` joints including jaw,
/// eyes, teeth, and surface joints) onto an existing skeleton `s`.
fn compact_facial_joints(doc: &mut Document, s: &mut Skeleton) -> usize {
    let start = s.names.len();
    s.add(doc, "FACIAL_C_Neck1Root", Some("neck_01"), [0., 2., 155.]);
    s.add(doc, "FACIAL_C_Neck2Root", Some("neck_02"), [0., 2., 160.]);
    s.add(doc, "FACIAL_C_FacialRoot", Some("head"), [0., 2., 168.]);
    s.add(doc, "FACIAL_C_Jaw", Some("FACIAL_C_FacialRoot"), [0., 1., 166.]);
    s.add(doc, "FACIAL_L_Eye", Some("FACIAL_C_FacialRoot"), [3.2, 9., 172.]);
    s.add(doc, "FACIAL_R_Eye", Some("FACIAL_C_FacialRoot"), [-3.2, 9., 172.]);
    s.add(doc, "FACIAL_C_TeethUpper", Some("FACIAL_C_FacialRoot"), [0., 8., 165.]);
    s.add(doc, "FACIAL_C_TeethLower", Some("FACIAL_C_Jaw"), [0., 8., 163.]);
    s.add(doc, "FACIAL_C_Skull", Some("FACIAL_C_FacialRoot"), [0., 0., 178.]);
    for (i, region) in REGIONS.iter().enumerate() {
        let z = 179. - 1.2 * i as f32;
        let low = matches!(*region, "LipLower" | "Chin" | "Jawline");
        let parent = if low { "FACIAL_C_Jaw" } else { "FACIAL_C_FacialRoot" };
        s.add(doc, &format!("FACIAL_L_{region}1"), Some(parent), [3.0, 11.5, z]);
        s.add(doc, &format!("FACIAL_R_{region}1"), Some(parent), [-3.0, 11.5, z]);
    }
    start
}

/// Build a synthetic UE5 MetaHuman Creator **Geometry Export** combined
/// full-body FBX: either one combined mesh per LOD (`single_mesh = true`) or
/// separate body and face mesh nodes in one FBX sharing a single unified skeleton.
pub(crate) fn combined_full_body(single_mesh: bool, named_shapes: bool) -> Vec<u8> {
    let mut doc = Document::new();
    let mut s = Skeleton::new();
    trunk(&mut doc, &mut s);
    limbs(&mut doc, &mut s);
    let facial_start = compact_facial_joints(&mut doc, &mut s);
    let all = (0..s.names.len()).collect::<Vec<_>>();
    let facial = (facial_start..s.names.len()).collect::<Vec<_>>();
    let slot = |name: &str| s.index[name];
    let torso = ["pelvis", "spine_01", "spine_02", "spine_03", "spine_04", "spine_05", "neck_01", "neck_02"]
        .map(slot);
    let head_slot = slot("head");
    let body_mat = doc.material("MI_Body_Baked");
    let teeth_mat = doc.material("MI_Teeth_Baked");
    let eye_l_mat = doc.material("MI_EyeL_Baked");
    let eye_r_mat = doc.material("MI_EyeR_Baked");
    let lash_mat = doc.material("MI_Eyelashes_Baked");

    let add_body_geom = |mesh: &mut Mesh, n: u32, lod: usize| {
        mesh.add_box([0., 0., 126.], [34., 20., 64.], n, |p| {
            nearest(&s, &torso, if lod >= 2 { 4 } else { 8 }, p)
                .into_iter()
                .map(|(i, w)| (torso[i], w))
                .collect()
        });
        for x in [1f32, -1.] {
            let side = if x > 0. { "l" } else { "r" };
            let one = |name: &str| vec![(slot(&format!("{name}_{side}")), 1.)];
            mesh.add_box([32. * x, 0., 150.], [28., 9., 9.], n, |_| one("upperarm"));
            mesh.add_box([59. * x, 0., 150.], [26., 8., 8.], n, |_| one("lowerarm"));
            mesh.add_box([79. * x, 0., 150.], [14., 8., 3.], n, |_| one("hand"));
            mesh.add_box([9. * x, 0., 72.], [15., 16., 44.], n, |_| one("thigh"));
            mesh.add_box([9. * x, 0., 30.], [12., 13., 40.], n, |_| one("calf"));
            mesh.add_box([9. * x, 6., 4.5], [10., 26., 9.], n, |p| {
                if p.y > 12. { one("ball") } else { one("foot") }
            });
        }
    };

    let add_face_geom = |mesh: &mut Mesh, ids: &mut Vec<i64>, head_mat: i64, n: u32, lod: usize| {
        let one = |name: &str| vec![(slot(name), 1.)];
        let before = mesh.triangles.len();
        mesh.add_box([0., 2., 170.], [16., 20., 24.], n, |p| {
            let near = nearest(&s, &facial, if lod >= 2 { 3 } else { 7 }, p);
            let mut rows = near
                .into_iter()
                .map(|(i, w)| (facial[i], w * 0.7))
                .collect::<Vec<_>>();
            rows.push((head_slot, 0.3));
            rows
        });
        let s_head = ids.len() as u32;
        ids.push(head_mat);
        mesh.slots.extend(std::iter::repeat_n(s_head, mesh.triangles.len() - before));

        let before = mesh.triangles.len();
        mesh.add_box([0., 8., 165.6], [5., 2., 1.], 1, |_| one("FACIAL_C_TeethUpper"));
        mesh.add_box([0., 8., 164.2], [5., 2., 1.], 1, |_| one("FACIAL_C_TeethLower"));
        let s_teeth = ids.len() as u32;
        ids.push(teeth_mat);
        mesh.slots.extend(std::iter::repeat_n(s_teeth, mesh.triangles.len() - before));

        let before = mesh.triangles.len();
        mesh.add_box([3.2, 10., 172.], [2.4, 2.4, 2.4], 1, |_| one("FACIAL_L_Eye"));
        let s_el = ids.len() as u32;
        ids.push(eye_l_mat);
        mesh.slots.extend(std::iter::repeat_n(s_el, mesh.triangles.len() - before));

        let before = mesh.triangles.len();
        mesh.add_box([-3.2, 10., 172.], [2.4, 2.4, 2.4], 1, |_| one("FACIAL_R_Eye"));
        let s_er = ids.len() as u32;
        ids.push(eye_r_mat);
        mesh.slots.extend(std::iter::repeat_n(s_er, mesh.triangles.len() - before));

        if lod == 0 {
            let before = mesh.triangles.len();
            mesh.add_box([0., 11.6, 173.4], [10., 0.6, 0.1], 1, |_| one("FACIAL_C_FacialRoot"));
            let s_lash = ids.len() as u32;
            ids.push(lash_mat);
            mesh.slots.extend(std::iter::repeat_n(s_lash, mesh.triangles.len() - before));
        }
    };

    if single_mesh {
        let group = doc.group(&format!("SKM_{NAME}_CombinedMesh"), 0, true);
        for (lod, n) in [4u32, 2, 1].into_iter().enumerate() {
            let mut mesh = Mesh::default();
            let mut ids = vec![];
            let before = mesh.triangles.len();
            add_body_geom(&mut mesh, n, lod);
            let s_body = ids.len() as u32;
            ids.push(body_mat);
            mesh.slots.extend(std::iter::repeat_n(s_body, mesh.triangles.len() - before));

            let head_vertex_start = mesh.positions.len() as u32;
            let head_mat = doc.material(&format!("MI_Face_Skin_Baked_LOD{lod}"));
            add_face_geom(&mut mesh, &mut ids, head_mat, n, lod);

            if lod == 0 && named_shapes {
                for (label, offset) in [
                    ("jawOpen", [0., 0., -1.5]),
                    ("eyeBlinkLeft", [0., 0.2, -0.4]),
                    ("mouthSmileLeft", [0.6, 0., 0.5]),
                    ("browDownLeft", [0., 0., -0.5]),
                    ("browInnerUp", [0., 0., 0.7]),
                ] {
                    mesh.shapes.push((
                        label.into(),
                        (head_vertex_start..head_vertex_start + 12)
                            .map(|v| (v, offset))
                            .collect(),
                    ));
                }
            }
            doc.mesh(
                &format!("SKM_{NAME}_CombinedMesh_LOD{lod}"),
                group,
                &mesh,
                &ids,
                &s.palette(all.iter().copied()),
            );
        }
    } else {
        let body_group = doc.group(&format!("SKM_{NAME}_BodyMesh"), 0, true);
        let face_group = doc.group(&format!("SKM_{NAME}_FaceMesh"), 0, true);
        for (lod, n) in [4u32, 2, 1].into_iter().enumerate() {
            let mut bmesh = Mesh::default();
            add_body_geom(&mut bmesh, n, lod);
            doc.mesh(
                &format!("SKM_{NAME}_BodyMesh_LOD{lod}"),
                body_group,
                &bmesh,
                &[body_mat],
                &s.palette(all.iter().copied()),
            );

            let mut fmesh = Mesh::default();
            let mut ids = vec![];
            let head_mat = doc.material(&format!("MI_Face_Skin_Baked_LOD{lod}"));
            add_face_geom(&mut fmesh, &mut ids, head_mat, n, lod);
            if lod == 0 && named_shapes {
                for (label, offset) in [
                    ("jawOpen", [0., 0., -1.5]),
                    ("eyeBlinkLeft", [0., 0.2, -0.4]),
                    ("mouthSmileLeft", [0.6, 0., 0.5]),
                    ("browDownLeft", [0., 0., -0.5]),
                    ("browInnerUp", [0., 0., 0.7]),
                ] {
                    fmesh.shapes.push((label.into(), (0..12).map(|v| (v, offset)).collect()));
                }
            }
            doc.mesh(
                &format!("SKM_{NAME}_FaceMesh_LOD{lod}"),
                face_group,
                &fmesh,
                &ids,
                &s.palette(all.iter().copied()),
            );
        }
    }
    doc.finish()
}

#[derive(Clone, Copy)]
pub(crate) enum TeethBug {
    /// Teeth-skinned triangles live inside the `MI_Face_Skin_Baked_LOD0` head section.
    TeethInHeadSection,
    /// UE5 misassigned `MI_Teeth_Baked` onto the face section covering head + teeth.
    TeethMaterialOnFaceSection,
    /// DNA-named `head_lod0_mesh` carries separate `MI_Face_Skin_Baked_LOD0` and `MI_Teeth_Baked` slots.
    MultiSectionDnaHeadMesh,
}

/// Build a compact face FBX reproducing the three teeth-on-face export layouts.
pub(crate) fn face_with_teeth_bug(mode: TeethBug) -> Vec<u8> {
    let mut doc = Document::new();
    let mut s = Skeleton::new();
    trunk(&mut doc, &mut s);
    let facial_start = compact_facial_joints(&mut doc, &mut s);
    let all = (0..s.names.len()).collect::<Vec<_>>();
    let facial = (facial_start..s.names.len()).collect::<Vec<_>>();
    let slot = |name: &str| s.index[name];
    let head_slot = slot("head");
    let one = |name: &str| vec![(slot(name), 1.)];

    let head_mat = doc.material("MI_Face_Skin_Baked_LOD0");
    let teeth_mat = doc.material("MI_Teeth_Baked");
    let eye_l_mat = doc.material("MI_EyeL_Baked");
    let eye_r_mat = doc.material("MI_EyeR_Baked");

    let mut mesh = Mesh::default();
    let mut ids = Vec::new();

    match mode {
        TeethBug::TeethInHeadSection | TeethBug::TeethMaterialOnFaceSection => {
            let before = mesh.triangles.len();
            // Head skin vertices weighted to head + non-teeth facial joints.
            let non_teeth_facial: Vec<usize> = facial
                .iter()
                .copied()
                .filter(|&j| !s.names[j].contains("Teeth"))
                .collect();
            mesh.add_box([0., 2., 170.], [16., 20., 24.], 2, |p| {
                let near = nearest(&s, &non_teeth_facial, 3, p);
                let mut rows = near
                    .into_iter()
                    .map(|(i, w)| (non_teeth_facial[i], w * 0.7))
                    .collect::<Vec<_>>();
                rows.push((head_slot, 0.3));
                rows
            });
            // Teeth triangles in the SAME material section, skinned to TeethUpper/TeethLower.
            mesh.add_box([0., 8., 165.6], [5., 2., 1.], 1, |_| one("FACIAL_C_TeethUpper"));
            mesh.add_box([0., 8., 164.2], [5., 2., 1.], 1, |_| one("FACIAL_C_TeethLower"));
            let mat = match mode {
                TeethBug::TeethInHeadSection => head_mat,
                TeethBug::TeethMaterialOnFaceSection => teeth_mat,
                TeethBug::MultiSectionDnaHeadMesh => unreachable!(),
            };
            ids.push(mat);
            mesh.slots.extend(std::iter::repeat_n(0u32, mesh.triangles.len() - before));
        }
        TeethBug::MultiSectionDnaHeadMesh => {
            let before = mesh.triangles.len();
            mesh.add_box([0., 2., 170.], [16., 20., 24.], 2, |_| vec![(head_slot, 1.)]);
            ids.push(head_mat);
            mesh.slots.extend(std::iter::repeat_n(0u32, mesh.triangles.len() - before));

            let before = mesh.triangles.len();
            mesh.add_box([0., 8., 165.6], [5., 2., 1.], 1, |_| one("FACIAL_C_TeethUpper"));
            mesh.add_box([0., 8., 164.2], [5., 2., 1.], 1, |_| one("FACIAL_C_TeethLower"));
            ids.push(teeth_mat);
            mesh.slots.extend(std::iter::repeat_n(1u32, mesh.triangles.len() - before));
        }
    }

    let before = mesh.triangles.len();
    mesh.add_box([3.2, 10., 172.], [2.4, 2.4, 2.4], 1, |_| one("FACIAL_L_Eye"));
    let s_el = ids.len() as u32;
    ids.push(eye_l_mat);
    mesh.slots.extend(std::iter::repeat_n(s_el, mesh.triangles.len() - before));

    let before = mesh.triangles.len();
    mesh.add_box([-3.2, 10., 172.], [2.4, 2.4, 2.4], 1, |_| one("FACIAL_R_Eye"));
    let s_er = ids.len() as u32;
    ids.push(eye_r_mat);
    mesh.slots.extend(std::iter::repeat_n(s_er, mesh.triangles.len() - before));

    // Include a standard morph shape to prove morph targets survive section splitting.
    mesh.shapes.push((
        "jawOpen".into(),
        (0..12).map(|v| (v, [0., 0., -1.5])).collect(),
    ));

    let node_name = match mode {
        TeethBug::MultiSectionDnaHeadMesh => "head_lod0_mesh",
        _ => "SKM_Aria_FaceMesh_LOD0",
    };
    doc.mesh(node_name, 0, &mesh, &ids, &s.palette(all.iter().copied()));
    doc.finish()
}

/// Synthetic MetaHuman DCC Export PNG texture set (using DCC naming conventions
/// including directory-hinted maps, packed SRMF/ORM maps, and wrinkle normals).
pub(crate) fn dcc_textures() -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    for (path, color) in [
        ("Aria/Textures/head_color_map.png", [196, 150, 128, 255]),
        ("Aria/Textures/head_normal_map.png", [128, 128, 255, 255]),
        ("Aria/Textures/head_cavity_map.png", [210, 210, 210, 255]),
        ("Aria/Textures/head_srmf_map.png", [180, 96, 64, 220]),
        ("Aria/Textures/head_wm1_normal_map.png", [160, 128, 240, 255]),
        ("Aria/Textures/head_wm2_normal_map.png", [96, 160, 240, 255]),
        ("Aria/Textures/head_wrinkle_regions.png", [255, 128, 64, 32]),
        ("Aria/Maps/Body/color_map.png", [190, 146, 124, 255]),
        ("Aria/Maps/Body/normal_map.png", [128, 128, 255, 255]),
        ("Aria/Maps/Body/orm_map.png", [140, 200, 32, 255]),
        ("Aria/Textures/teeth_color_map.png", [236, 230, 214, 255]),
        ("Aria/Textures/eyes_color_map.png", [240, 240, 236, 255]),
        ("Aria/Textures/eyelashes_opacity_map.png", [20, 16, 12, 0]),
        ("Aria/Textures/hair_coverage_map.png", [255, 255, 255, 0]),
    ] {
        out.insert(path.to_string(), png(16, color, false));
    }
    out
}

/// Synthetic binary Ogawa Alembic `.abc` hair strand groom with 12 curves,
/// 4 guide curves, width and flow attributes.
pub(crate) fn ogawa_groom() -> Vec<u8> {
    let mut positions = Vec::new();
    let mut widths_cm = Vec::new();
    let mut guides = Vec::new();
    for c in 0..12 {
        let x = -5.5 + c as f32;
        for step in 0..5 {
            positions.push([x, -5.0, 178.0 - step as f32 * 4.0]);
        }
        // 0.007..0.014 cm => 0.07..0.14 mm
        widths_cm.push(if c == 0 { 0.007 } else if c == 11 { 0.014 } else { 0.010 });
        guides.push(i32::from(c % 3 == 0));
    }
    super::super::strands::synthetic_abc::OgawaGroomBuilder {
        curve_vertices: vec![5; 12],
        positions,
        widths_cm,
        guides,
        has_root_uv: true,
        has_flow: true,
        has_group_id: true,
    }
    .encode()
}
