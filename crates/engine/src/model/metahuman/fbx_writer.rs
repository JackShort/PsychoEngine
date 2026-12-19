//! Minimal ASCII FBX 7.4 writer for synthetic test sources. It emits only
//! what the importer reads: limb nodes, LOD groups, skinned triangle meshes,
//! blend shape channels and named materials. Units are centimetres with Z up,
//! as in an Unreal Engine export.
use glam::{Mat4, Vec3};
use std::fmt::Write;

#[derive(Default, Clone)]
pub(crate) struct Mesh {
    pub positions: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub triangles: Vec<[u32; 3]>,
    /// Per vertex, a list of joint slot and weight.
    pub weights: Vec<Vec<(usize, f32)>>,
    /// Channel name and sparse offsets in centimetres.
    pub shapes: Vec<(String, Vec<(u32, [f32; 3])>)>,
    /// Material slot per triangle. Empty puts every triangle in slot 0.
    pub slots: Vec<u32>,
}
impl Mesh {
    /// A box subdivided `n` times along each face edge, bound by `bind`.
    pub fn add_box(
        &mut self,
        center: [f32; 3],
        size: [f32; 3],
        n: u32,
        mut bind: impl FnMut(Vec3) -> Vec<(usize, f32)>,
    ) {
        let (c, half) = (Vec3::from_array(center), Vec3::from_array(size) * 0.5);
        for axis in 0..3 {
            for sign in [-1f32, 1.] {
                let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                let base = self.positions.len() as u32;
                for i in 0..=n {
                    for j in 0..=n {
                        let (s, t) = (i as f32 / n as f32, j as f32 / n as f32);
                        let mut p = Vec3::ZERO;
                        p[axis] = sign * half[axis];
                        p[u] = (2. * s - 1.) * half[u];
                        p[v] = (2. * t - 1.) * half[v];
                        let p = c + p;
                        self.positions.push(p.to_array());
                        self.uvs.push([
                            (axis as f32 + s) / 3.,
                            (if sign > 0. { 0.5 } else { 0. }) + t * 0.5,
                        ]);
                        self.weights.push(bind(p));
                    }
                }
                for i in 0..n {
                    for j in 0..n {
                        let a = base + i * (n + 1) + j;
                        let (b, d, e) = (a + n + 1, a + 1, a + n + 2);
                        if sign > 0. {
                            self.triangles.extend([[a, b, e], [a, e, d]]);
                        } else {
                            self.triangles.extend([[a, e, b], [a, d, e]]);
                        }
                    }
                }
            }
        }
    }
}

const TICKS: f64 = 46_186_158_000.;

pub(crate) struct Document {
    next: i64,
    objects: String,
    links: String,
}
fn list<T: std::fmt::Display>(values: impl IntoIterator<Item = T>) -> (usize, String) {
    let mut out = String::new();
    let mut n = 0;
    for v in values {
        if n > 0 {
            out.push(',');
        }
        write!(out, "{v}").unwrap();
        n += 1;
    }
    (n, out)
}
fn matrix(m: Mat4) -> String {
    list(m.to_cols_array().map(|x| x as f64)).1
}
impl Document {
    pub fn new() -> Self {
        Self {
            next: 1000,
            objects: String::new(),
            links: String::new(),
        }
    }
    fn id(&mut self) -> i64 {
        self.next += 1;
        self.next
    }
    fn link(&mut self, child: i64, parent: i64) {
        writeln!(self.links, "    C: \"OO\",{child},{parent}").unwrap();
    }
    fn model(&mut self, name: &str, kind: &str, parent: i64, properties: &str) -> i64 {
        let id = self.id();
        write!(
            self.objects,
            "    Model: {id}, \"Model::{name}\", \"{kind}\" {{\n        Version: 232\n        Properties70: {{\n{properties}        }}\n    }}\n"
        )
        .unwrap();
        self.link(id, parent);
        id
    }
    /// A limb node. `pre` is a pre-rotation in degrees about X, Y and Z.
    pub fn joint(&mut self, name: &str, parent: i64, t: [f32; 3], pre: [f32; 3]) -> i64 {
        let mut p = format!(
            "            P: \"Lcl Translation\", \"Lcl Translation\", \"\", \"A\",{},{},{}\n",
            t[0], t[1], t[2]
        );
        if pre != [0.; 3] {
            writeln!(
                p,
                "            P: \"RotationActive\", \"bool\", \"\", \"\",1\n            P: \"PreRotation\", \"Vector3D\", \"Vector\", \"\",{},{},{}",
                pre[0], pre[1], pre[2]
            )
            .unwrap();
        }
        let id = self.model(name, "LimbNode", parent, &p);
        let attr = self.id();
        write!(
            self.objects,
            "    NodeAttribute: {attr}, \"NodeAttribute::{name}\", \"LimbNode\" {{\n        TypeFlags: \"Skeleton\"\n    }}\n"
        )
        .unwrap();
        self.link(attr, id);
        id
    }
    /// A transform-only parent. `lod` marks an FBX level-of-detail group.
    pub fn group(&mut self, name: &str, parent: i64, lod: bool) -> i64 {
        if !lod {
            return self.model(name, "Null", parent, "");
        }
        let id = self.model(name, "LodGroup", parent, "");
        let attr = self.id();
        write!(
            self.objects,
            "    NodeAttribute: {attr}, \"NodeAttribute::{name}\", \"LodGroup\" {{\n        TypeFlags: \"LodGroup\"\n    }}\n"
        )
        .unwrap();
        self.link(attr, id);
        id
    }
    pub fn material(&mut self, name: &str) -> i64 {
        let id = self.id();
        write!(
            self.objects,
            "    Material: {id}, \"Material::{name}\", \"\" {{\n        Version: 102\n        ShadingModel: \"lambert\"\n        Properties70: {{\n            P: \"DiffuseColor\", \"Color\", \"\", \"A\",0.8,0.8,0.8\n        }}\n    }}\n"
        )
        .unwrap();
        id
    }
    /// `joints` gives each palette slot's node and bind matrix in the
    /// document's own space. Skinned meshes sit at the scene origin.
    pub fn mesh(
        &mut self,
        name: &str,
        parent: i64,
        mesh: &Mesh,
        materials: &[i64],
        joints: &[(i64, Mat4)],
    ) -> i64 {
        let geometry = self.id();
        let (count, points) = list(mesh.positions.iter().flatten());
        let (corners, polygons) = list(
            mesh.triangles
                .iter()
                .flat_map(|t| [t[0] as i64, t[1] as i64, -(t[2] as i64) - 1]),
        );
        let (uv_count, uv) = list(mesh.uvs.iter().flatten());
        let (_, uv_index) = list(mesh.triangles.iter().flatten());
        let (mapping, (slot_count, slots)) = if mesh.slots.is_empty() {
            ("AllSame", (1, "0".to_string()))
        } else {
            assert_eq!(mesh.slots.len(), mesh.triangles.len());
            ("ByPolygon", list(mesh.slots.iter()))
        };
        write!(
            self.objects,
            "    Geometry: {geometry}, \"Geometry::{name}\", \"Mesh\" {{\n        Vertices: *{count} {{ a: {points} }}\n        PolygonVertexIndex: *{corners} {{ a: {polygons} }}\n        LayerElementUV: 0 {{\n            Version: 101\n            Name: \"uv\"\n            MappingInformationType: \"ByPolygonVertex\"\n            ReferenceInformationType: \"IndexToDirect\"\n            UV: *{uv_count} {{ a: {uv} }}\n            UVIndex: *{corners} {{ a: {uv_index} }}\n        }}\n        LayerElementMaterial: 0 {{\n            Version: 101\n            Name: \"\"\n            MappingInformationType: \"{mapping}\"\n            ReferenceInformationType: \"IndexToDirect\"\n            Materials: *{slot_count} {{ a: {slots} }}\n        }}\n        Layer: 0 {{\n            Version: 100\n            LayerElement: {{\n                Type: \"LayerElementUV\"\n                TypedIndex: 0\n            }}\n            LayerElement: {{\n                Type: \"LayerElementMaterial\"\n                TypedIndex: 0\n            }}\n        }}\n    }}\n"
        )
        .unwrap();
        let node = self.model(name, "Mesh", parent, "");
        self.link(geometry, node);
        for &material in materials {
            self.link(material, node);
        }
        if !joints.is_empty() {
            let skin = self.id();
            write!(
                self.objects,
                "    Deformer: {skin}, \"Deformer::{name}\", \"Skin\" {{\n        Version: 101\n        Link_DeformAcuracy: 50\n    }}\n"
            )
            .unwrap();
            self.link(skin, geometry);
            for (slot, (joint, bind)) in joints.iter().enumerate() {
                let rows = mesh
                    .weights
                    .iter()
                    .enumerate()
                    .filter_map(|(v, list)| {
                        list.iter().find(|(s, w)| *s == slot && *w > 0.).map(|x| (v, x.1))
                    })
                    .collect::<Vec<_>>();
                // Unreal writes every joint of the reference skeleton as a
                // cluster, including joints without any influence.
                let cluster = self.id();
                write!(
                    self.objects,
                    "    Deformer: {cluster}, \"SubDeformer::{name}-{slot}\", \"Cluster\" {{\n        Version: 100\n        UserData: \"\", \"\"\n"
                )
                .unwrap();
                if !rows.is_empty() {
                    let (n, indices) = list(rows.iter().map(|r| r.0));
                    let (_, values) = list(rows.iter().map(|r| r.1));
                    write!(
                        self.objects,
                        "        Indexes: *{n} {{ a: {indices} }}\n        Weights: *{n} {{ a: {values} }}\n"
                    )
                    .unwrap();
                }
                write!(
                    self.objects,
                    "        Transform: *16 {{ a: {} }}\n        TransformLink: *16 {{ a: {} }}\n    }}\n",
                    matrix(bind.inverse()),
                    matrix(*bind)
                )
                .unwrap();
                self.link(cluster, skin);
                self.link(*joint, cluster);
            }
        }
        if !mesh.shapes.is_empty() {
            let blend = self.id();
            write!(
                self.objects,
                "    Deformer: {blend}, \"Deformer::{name}_blendShapes\", \"BlendShape\" {{\n        Version: 100\n    }}\n"
            )
            .unwrap();
            self.link(blend, geometry);
            for (label, offsets) in &mesh.shapes {
                let channel = self.id();
                let shape = self.id();
                let (n, indices) = list(offsets.iter().map(|o| o.0));
                let (m, values) = list(offsets.iter().flat_map(|o| o.1));
                write!(
                    self.objects,
                    "    Deformer: {channel}, \"SubDeformer::{label}\", \"BlendShapeChannel\" {{\n        Version: 100\n        DeformPercent: 0\n        FullWeights: *1 {{ a: 100 }}\n    }}\n    Geometry: {shape}, \"Geometry::{label}\", \"Shape\" {{\n        Version: 100\n        Indexes: *{n} {{ a: {indices} }}\n        Vertices: *{m} {{ a: {values} }}\n    }}\n"
                )
                .unwrap();
                self.link(channel, blend);
                self.link(shape, channel);
            }
        }
        node
    }
    /// An animation stack with one layer. Returns the layer.
    pub fn stack(&mut self, name: &str, seconds: f64) -> i64 {
        let stack = self.id();
        let layer = self.id();
        let stop = (seconds * TICKS) as i64;
        write!(
            self.objects,
            "    AnimationStack: {stack}, \"AnimStack::{name}\", \"\" {{\n        Properties70: {{\n            P: \"LocalStart\", \"KTime\", \"Time\", \"\",0\n            P: \"LocalStop\", \"KTime\", \"Time\", \"\",{stop}\n            P: \"ReferenceStart\", \"KTime\", \"Time\", \"\",0\n            P: \"ReferenceStop\", \"KTime\", \"Time\", \"\",{stop}\n        }}\n    }}\n    AnimationLayer: {layer}, \"AnimLayer::Layer\", \"\" {{\n    }}\n"
        )
        .unwrap();
        self.link(layer, stack);
        layer
    }
    /// Linear keys on `Lcl Translation` or `Lcl Rotation` (degrees).
    pub fn animate(&mut self, layer: i64, model: i64, property: &str, keys: &[(f64, [f32; 3])]) {
        let node = self.id();
        let first = keys[0].1;
        write!(
            self.objects,
            "    AnimationCurveNode: {node}, \"AnimCurveNode::{}\", \"\" {{\n        Properties70: {{\n            P: \"d|X\", \"Number\", \"\", \"A\",{}\n            P: \"d|Y\", \"Number\", \"\", \"A\",{}\n            P: \"d|Z\", \"Number\", \"\", \"A\",{}\n        }}\n    }}\n",
            &property[4..5], first[0], first[1], first[2]
        )
        .unwrap();
        self.link(node, layer);
        writeln!(self.links, "    C: \"OP\",{node},{model},\"{property}\"").unwrap();
        let n = keys.len();
        let (_, times) = list(keys.iter().map(|k| (k.0 * TICKS) as i64));
        let (_, flags) = list(std::iter::repeat_n(4, n));
        let (_, data) = list(std::iter::repeat_n(0, n * 4));
        let (_, counts) = list(std::iter::repeat_n(1, n));
        for (axis, label) in ["d|X", "d|Y", "d|Z"].into_iter().enumerate() {
            let curve = self.id();
            let (_, values) = list(keys.iter().map(|k| k.1[axis]));
            write!(
                self.objects,
                "    AnimationCurve: {curve}, \"AnimCurve::\", \"\" {{\n        Default: 0\n        KeyVer: 4008\n        KeyTime: *{n} {{ a: {times} }}\n        KeyValueFloat: *{n} {{ a: {values} }}\n        KeyAttrFlags: *{n} {{ a: {flags} }}\n        KeyAttrDataFloat: *{} {{ a: {data} }}\n        KeyAttrRefCount: *{n} {{ a: {counts} }}\n    }}\n",
                n * 4
            )
            .unwrap();
            writeln!(self.links, "    C: \"OP\",{curve},{node},\"{label}\"").unwrap();
        }
    }
    pub fn finish(self) -> Vec<u8> {
        format!(
            "; FBX 7.4.0 project file\nFBXHeaderExtension: {{\n    FBXHeaderVersion: 1003\n    FBXVersion: 7400\n}}\nGlobalSettings: {{\n    Version: 1000\n    Properties70: {{\n        P: \"UpAxis\", \"int\", \"Integer\", \"\",2\n        P: \"UpAxisSign\", \"int\", \"Integer\", \"\",1\n        P: \"FrontAxis\", \"int\", \"Integer\", \"\",1\n        P: \"FrontAxisSign\", \"int\", \"Integer\", \"\",-1\n        P: \"CoordAxis\", \"int\", \"Integer\", \"\",0\n        P: \"CoordAxisSign\", \"int\", \"Integer\", \"\",1\n        P: \"UnitScaleFactor\", \"double\", \"Number\", \"\",1\n    }}\n}}\nObjects: {{\n{}}}\nConnections: {{\n{}}}\n",
            self.objects, self.links
        )
        .into_bytes()
    }
}
