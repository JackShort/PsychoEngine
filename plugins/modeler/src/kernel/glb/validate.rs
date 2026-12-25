//! Check a GLB against the rules of the glTF 2.0 specification that this
//! writer could break. The codes are those of the Khronos glTF validator, so
//! a finding here can be looked up there. It does not cover extensions or
//! features the writer never uses: sparse accessors, morph targets, matrices
//! on nodes, external files.
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Information,
}
#[derive(Clone, Debug, Serialize)]
pub struct Issue {
    pub severity: Severity,
    pub code: &'static str,
    /// JSON pointer into the file.
    pub at: String,
    pub message: String,
}
use Severity::{Error, Information, Warning};

/// Issues, worst first, at most a hundred.
pub fn validate(file: &[u8]) -> Vec<Issue> {
    let mut check = Check::default();
    if let Some((doc, bin)) = check.container(file) {
        (check.doc, check.bin) = (doc, bin);
        check.all();
    }
    check.issues.sort_by_key(|i| i.severity);
    check.issues.truncate(100);
    check.issues
}

#[derive(Default)]
struct Check<'a> {
    doc: Value,
    bin: &'a [u8],
    issues: Vec<Issue>,
    /// What each buffer view and accessor is used for.
    views: BTreeMap<usize, &'static str>,
    accessors: BTreeMap<usize, &'static str>,
    used: BTreeSet<(&'static str, usize)>,
}
/// An accessor's numbers. Normalized integers come as fractions.
struct Numbers {
    x: Vec<f64>,
    width: usize,
    component: u64,
    normalized: bool,
    bounds: bool,
}
impl Numbers {
    fn rows(&self) -> std::slice::ChunksExact<'_, f64> {
        self.x.chunks_exact(self.width)
    }
    fn count(&self) -> usize {
        self.x.len() / self.width
    }
    fn is(&self, width: usize, components: &[u64]) -> bool {
        self.width == width && components.contains(&self.component)
    }
}
const FLOAT: u64 = 5126;
const BYTE: u64 = 5121;
const SHORT: u64 = 5123;
const INT: u64 = 5125;

fn word(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
}
fn index(v: &Value) -> Option<usize> {
    v.as_u64().map(|x| x as usize)
}
fn length(x: &[f64]) -> f64 {
    x.iter().map(|x| x * x).sum::<f64>().sqrt()
}

impl<'a> Check<'a> {
    fn say(&mut self, severity: Severity, code: &'static str, at: impl Into<String>, message: impl Into<String>) {
        self.issues.push(Issue { severity, code, at: at.into(), message: message.into() });
    }
    fn list(&self, key: &str) -> Vec<Value> {
        self.doc[key].as_array().cloned().unwrap_or_default()
    }

    fn container(&mut self, b: &'a [u8]) -> Option<(Value, &'a [u8])> {
        if b.len() < 20 {
            self.say(Error, "GLB_UNEXPECTED_END_OF_HEADER", "", "The file is shorter than its header.");
            return None;
        }
        if &b[..4] != b"glTF" {
            self.say(Error, "GLB_INVALID_MAGIC", "", "The file does not start with glTF.");
            return None;
        }
        if word(b, 4) != Some(2) {
            self.say(Error, "GLB_INVALID_VERSION", "", "The container version is not 2.");
        }
        if word(b, 8) != Some(b.len()) {
            self.say(Error, "GLB_LENGTH_MISMATCH", "", "The header names another length than the file has.");
        }
        let mut at = 12;
        let mut chunks: Vec<(&[u8], &[u8])> = vec![];
        while at < b.len() {
            let (Some(n), Some(kind)) = (word(b, at), b.get(at + 4..at + 8)) else {
                self.say(Error, "GLB_UNEXPECTED_END_OF_CHUNK_HEADER", "", "A chunk header is cut off.");
                return None;
            };
            if n % 4 != 0 {
                self.say(Error, "GLB_CHUNK_LENGTH_UNALIGNED", "", format!("A chunk has {n} bytes, which is not a multiple of 4."));
            }
            let Some(data) = b.get(at + 8..at + 8 + n) else {
                self.say(Error, "GLB_CHUNK_TOO_BIG", "", "A chunk reaches past the end of the file.");
                return None;
            };
            chunks.push((kind, data));
            at += 8 + n;
        }
        if chunks.first().is_none_or(|c| c.0 != b"JSON") {
            self.say(Error, "GLB_UNEXPECTED_FIRST_CHUNK", "", "The first chunk is not JSON.");
            return None;
        }
        if chunks.len() > 2 || chunks.get(1).is_some_and(|c| c.0 != b"BIN\0") {
            self.say(Warning, "GLB_UNKNOWN_CHUNK_TYPE", "", "There is a chunk besides JSON and one BIN.");
        }
        match serde_json::from_slice(chunks[0].1) {
            Ok(doc) => Some((doc, chunks.get(1).map_or(&[][..], |c| c.1))),
            Err(e) => {
                self.say(Error, "INVALID_JSON", "", e.to_string());
                None
            }
        }
    }

    fn all(&mut self) {
        if self.doc["asset"]["version"] != "2.0" {
            self.say(Error, "UNKNOWN_ASSET_MAJOR_VERSION", "/asset/version", "The version has to be 2.0.");
        }
        let top: Vec<(String, bool)> =
            self.doc.as_object().into_iter().flatten().map(|(k, v)| (k.clone(), v.as_array().is_some_and(Vec::is_empty))).collect();
        for (key, _) in top.iter().filter(|t| t.1) {
            self.say(Error, "EMPTY_ENTITY", format!("/{key}"), "A list may not be empty.");
        }
        self.buffers();
        self.meshes();
        self.nodes();
        self.skins();
        self.animations();
        self.materials();
        self.unused();
    }

    fn buffers(&mut self) {
        let size = index(&self.doc["buffers"][0]["byteLength"]).unwrap_or(0);
        if size > self.bin.len() {
            self.say(Error, "BUFFER_BYTE_LENGTH_MISMATCH", "/buffers/0", "The buffer is longer than the BIN chunk.");
        } else if self.bin.len() > size + 3 {
            self.say(Warning, "BUFFER_GLB_CHUNK_TOO_BIG", "/buffers/0", "The BIN chunk has more than padding after the buffer.");
        }
        for (i, v) in self.list("bufferViews").iter().enumerate() {
            let (from, n) = (index(&v["byteOffset"]).unwrap_or(0), index(&v["byteLength"]).unwrap_or(0));
            if from + n > size || n == 0 {
                self.say(Error, "BUFFER_VIEW_TOO_LONG", format!("/bufferViews/{i}"), format!("{from} + {n} bytes do not fit in {size}."));
            }
        }
    }
    /// Read an accessor and note what it is for.
    fn numbers(&mut self, i: &Value, role: &'static str, target: Option<u64>) -> Option<Numbers> {
        let i = index(i)?;
        let at = format!("/accessors/{i}");
        let a = self.doc["accessors"][i].clone();
        let view = index(&a["bufferView"]);
        let v = view.map(|v| self.doc["bufferViews"][v].clone()).unwrap_or_default();
        if a.is_null() || v.is_null() {
            self.say(Error, "UNRESOLVED_REFERENCE", at, "There is no such accessor or buffer view.");
            return None;
        }
        let view = view?;
        if self.accessors.insert(i, role).is_some_and(|old| old != role) {
            self.say(Error, "ACCESSOR_USAGE_OVERRIDE", &at, format!("It is used as {role} and as something else."));
        }
        if self.views.insert(view, role).is_some_and(|old| old != role) {
            self.say(Error, "BUFFER_VIEW_TARGET_OVERRIDE", format!("/bufferViews/{view}"), "Two kinds of data share a buffer view.");
        }
        if v["target"].as_u64() != target {
            self.say(Error, "BUFFER_VIEW_TARGET_OVERRIDE", format!("/bufferViews/{view}"), format!("The target does not suit {role}."));
        }
        let component = a["componentType"].as_u64().unwrap_or(0);
        let bytes = match component {
            BYTE => 1,
            SHORT => 2,
            FLOAT | INT => 4,
            _ => {
                self.say(Error, "VALUE_NOT_IN_LIST", at, format!("Component type {component} is not used here."));
                return None;
            }
        };
        let width = match a["type"].as_str() {
            Some("SCALAR") => 1,
            Some("VEC2") => 2,
            Some("VEC3") => 3,
            Some("VEC4") => 4,
            Some("MAT4") => 16,
            _ => {
                self.say(Error, "VALUE_NOT_IN_LIST", at, "The accessor has an unknown type.");
                return None;
            }
        };
        let count = index(&a["count"]).unwrap_or(0);
        let (inner, start) = (index(&a["byteOffset"]).unwrap_or(0), index(&v["byteOffset"]).unwrap_or(0));
        let vertex = target == Some(34962);
        if inner % bytes != 0 {
            self.say(Error, "ACCESSOR_OFFSET_ALIGNMENT", &at, "The offset is not a multiple of the component size.");
        }
        if (inner + start) % bytes != 0 {
            self.say(Error, "ACCESSOR_TOTAL_OFFSET_ALIGNMENT", &at, "The data is not aligned to its component size.");
        }
        let step = index(&v["byteStride"]).unwrap_or(bytes * width);
        if vertex && (!step.is_multiple_of(4) || !(inner + start).is_multiple_of(4)) {
            self.say(Error, "MESH_PRIMITIVE_ACCESSOR_UNALIGNED", &at, "Vertex data has to start and step in fours.");
        }
        let length = index(&v["byteLength"]).unwrap_or(0);
        if count == 0 || inner + step * (count - 1) + bytes * width > length {
            self.say(Error, "ACCESSOR_TOO_LONG", at, format!("{count} elements do not fit in {length} bytes."));
            return None;
        }
        let normalized = a["normalized"] == true;
        let mut x = Vec::with_capacity(count * width);
        for row in 0..count {
            for k in 0..width {
                let p = start + inner + row * step + k * bytes;
                let raw = self.bin.get(p..p + bytes)?;
                let value = match component {
                    BYTE => f64::from(raw[0]) / if normalized { 255. } else { 1. },
                    SHORT => f64::from(u16::from_le_bytes([raw[0], raw[1]])) / if normalized { 65535. } else { 1. },
                    INT => f64::from(u32::from_le_bytes(raw.try_into().ok()?)),
                    _ => f64::from(f32::from_le_bytes(raw.try_into().ok()?)),
                };
                x.push(value);
            }
        }
        if x.iter().any(|x| !x.is_finite()) {
            self.say(Error, "ACCESSOR_INVALID_FLOAT", &at, "A number is infinite or not a number.");
        }
        for (key, code, best) in [("min", "ACCESSOR_MIN_MISMATCH", f64::min as fn(f64, f64) -> f64), ("max", "ACCESSOR_MAX_MISMATCH", f64::max)] {
            let Some(told) = a[key].as_array() else { continue };
            let right = told.len() == width
                && told.iter().enumerate().all(|(k, t)| {
                    let real = x.iter().skip(k).step_by(width).copied().reduce(best);
                    // As 32-bit numbers, which is what readers compare.
                    t.as_f64().map(|t| t as f32) == real.map(|r| r as f32)
                });
            if !right {
                self.say(Error, code, &at, format!("The {key} is not that of the data."));
            }
        }
        Some(Numbers { x, width, component, normalized, bounds: a["min"].is_array() && a["max"].is_array() })
    }

    fn meshes(&mut self) {
        for (i, mesh) in self.list("meshes").iter().enumerate() {
            let list = mesh["primitives"].as_array().cloned().unwrap_or_default();
            if list.is_empty() {
                self.say(Error, "EMPTY_ENTITY", format!("/meshes/{i}/primitives"), "A mesh needs a primitive.");
            }
            for (k, p) in list.iter().enumerate() {
                self.primitive(&format!("/meshes/{i}/primitives/{k}"), p);
            }
        }
    }
    fn primitive(&mut self, at: &str, p: &Value) {
        let mut count = None;
        let mut sets = [0; 3];
        for (name, i) in p["attributes"].as_object().cloned().unwrap_or_default() {
            let Some(x) = self.numbers(&i, "vertices", Some(34962)) else { continue };
            let at = format!("{at}/attributes/{name}");
            if count.replace(x.count()).is_some_and(|c| c != x.count()) {
                self.say(Error, "MESH_PRIMITIVE_UNEQUAL_ACCESSOR_COUNT", &at, "The attributes have different lengths.");
            }
            let fits = match name.as_str() {
                "POSITION" | "NORMAL" => x.is(3, &[FLOAT]),
                "TANGENT" => x.is(4, &[FLOAT]),
                "JOINTS_0" => x.is(4, &[BYTE, SHORT]) && !x.normalized,
                "WEIGHTS_0" => x.is(4, &[FLOAT]) || x.is(4, &[BYTE, SHORT]) && x.normalized,
                "COLOR_0" => [3, 4].into_iter().any(|w| x.is(w, &[FLOAT]) || x.is(w, &[BYTE, SHORT]) && x.normalized),
                _ if name.starts_with("TEXCOORD_") => x.is(2, &[FLOAT]) || x.is(2, &[BYTE, SHORT]) && x.normalized,
                _ if name.starts_with('_') => true,
                _ => {
                    self.say(Error, "MESH_PRIMITIVE_INVALID_ATTRIBUTE", &at, "The name is not one of the standard ones.");
                    continue;
                }
            };
            if !fits {
                self.say(Error, "MESH_PRIMITIVE_ATTRIBUTES_ACCESSOR_INVALID_FORMAT", &at, "The numbers have the wrong type for this attribute.");
                continue;
            }
            match name.as_str() {
                "POSITION" if !x.bounds => self.say(Error, "MESH_PRIMITIVE_POSITION_ACCESSOR_WITHOUT_BOUNDS", &at, "Positions need min and max."),
                "NORMAL" => {
                    if let Some(n) = x.rows().position(|n| (length(n) - 1.).abs() > 5e-4) {
                        self.say(Error, "ACCESSOR_VECTOR3_NON_UNIT", &at, format!("Normal {n} is not of length one."));
                    }
                }
                "TANGENT" => {
                    if let Some(n) = x.rows().position(|t| (length(&t[..3]) - 1.).abs() > 5e-4) {
                        self.say(Error, "ACCESSOR_VECTOR3_NON_UNIT", &at, format!("Tangent {n} is not of length one."));
                    }
                    if let Some(n) = x.rows().position(|t| t[3].abs() != 1.) {
                        self.say(Error, "ACCESSOR_INVALID_SIGN", &at, format!("Tangent {n} has another side than 1 or -1."));
                    }
                }
                "WEIGHTS_0" => {
                    sets[1] += 1;
                    if let Some(n) = x.rows().position(|w| (w.iter().sum::<f64>() - 1.).abs() > 2e-3) {
                        self.say(Error, "ACCESSOR_WEIGHTS_NON_NORMALIZED", &at, format!("The weights of vertex {n} do not sum to one."));
                    }
                }
                "JOINTS_0" => {
                    sets[0] += 1;
                    if let Some(w) = self.numbers(&p["attributes"]["WEIGHTS_0"], "vertices", Some(34962)) {
                        let pairs = || x.rows().zip(w.rows());
                        if pairs().any(|(j, w)| (0..4).any(|k| j[k] != 0. && w[k] == 0.)) {
                            self.say(Warning, "ACCESSOR_JOINTS_USED_ZERO_WEIGHT", &at, "A joint without weight has to be zero.");
                        }
                        if pairs().any(|(j, w)| (0..4).any(|a| (0..a).any(|b| j[a] == j[b] && w[a] > 0. && w[b] > 0.))) {
                            self.say(Error, "ACCESSOR_JOINTS_INDEX_DUPLICATE", &at, "A vertex names one joint twice.");
                        }
                    }
                }
                _ if name.starts_with("TEXCOORD_") => sets[2] += 1,
                _ => {}
            }
        }
        for (k, target) in p["targets"].as_array().into_iter().flatten().enumerate() {
            for (name, i) in target.as_object().into_iter().flatten() {
                let at = format!("{at}/targets/{k}/{name}");
                let Some(x) = self.numbers(i, "vertices", Some(34962)) else { continue };
                if !matches!(name.as_str(), "POSITION" | "NORMAL" | "TANGENT") || !x.is(3, &[FLOAT]) {
                    self.say(Error, "MESH_PRIMITIVE_ATTRIBUTES_ACCESSOR_INVALID_FORMAT", at, "A shape shifts positions, normals or tangents, by three floats.");
                } else if count != Some(x.count()) {
                    self.say(Error, "MESH_PRIMITIVE_UNEQUAL_ACCESSOR_COUNT", at, "The attributes have different lengths.");
                } else if name == "POSITION" && !x.bounds {
                    self.say(Error, "MESH_PRIMITIVE_POSITION_ACCESSOR_WITHOUT_BOUNDS", at, "Positions need min and max.");
                }
            }
        }
        if p["attributes"]["POSITION"].is_null() {
            self.say(Error, "MESH_PRIMITIVE_NO_POSITION", at, "There are no positions.");
        }
        if sets[0] != sets[1] {
            self.say(Error, "MESH_PRIMITIVE_JOINTS_WEIGHTS_MISMATCH", at, "Joints and weights belong together.");
        }
        if !p["indices"].is_null()
            && let Some(x) = self.numbers(&p["indices"], "indices", Some(34963))
        {
            let at = format!("{at}/indices");
            if !x.is(1, &[BYTE, SHORT, INT]) || x.normalized {
                self.say(Error, "MESH_PRIMITIVE_INDICES_ACCESSOR_INVALID_FORMAT", &at, "Indices are whole numbers.");
                return;
            }
            let restart = [(BYTE, 255.), (SHORT, 65535.), (INT, 4294967295.)].iter().find(|r| r.0 == x.component).unwrap().1;
            if x.x.contains(&restart) {
                self.say(Error, "ACCESSOR_INDEX_PRIMITIVE_RESTART", &at, "The largest value of a type may not be an index.");
            }
            if x.x.iter().any(|&i| i as usize >= count.unwrap_or(0)) {
                self.say(Error, "ACCESSOR_INDEX_OOB", &at, "An index names a vertex that is not there.");
            }
            if x.count() % 3 != 0 {
                self.say(Warning, "MESH_PRIMITIVE_INCOMPATIBLE_MODE", &at, "The indices do not make whole triangles.");
            }
            let flat = x.x.as_chunks::<3>().0.iter().filter(|t| t[0] == t[1] || t[1] == t[2] || t[2] == t[0]).count();
            if flat > 0 {
                self.say(Information, "ACCESSOR_INDEX_TRIANGLE_DEGENERATE", &at, format!("{flat} triangles have no area."));
            }
        }
        if let Some(m) = index(&p["material"]) {
            self.used.insert(("materials", m));
            let material = &self.doc["materials"][m];
            let pbr = &material["pbrMetallicRoughness"];
            let slots = [&pbr["baseColorTexture"], &pbr["metallicRoughnessTexture"], &material["normalTexture"], &material["occlusionTexture"], &material["emissiveTexture"]];
            let needs = slots.iter().filter(|t| !t.is_null()).map(|t| t["texCoord"].as_u64().unwrap_or(0) + 1).max().unwrap_or(0);
            if material.is_null() {
                self.say(Error, "UNRESOLVED_REFERENCE", at, format!("There is no material {m}."));
            } else if needs > sets[2] {
                self.say(Error, "MESH_PRIMITIVE_TOO_FEW_TEXCOORDS", at, "The material has a texture and the primitive no texture coordinates.");
            }
        }
    }

    /// The node above each node.
    fn parents(&self) -> Vec<Option<usize>> {
        let nodes = self.list("nodes");
        let mut out = vec![None; nodes.len()];
        for (i, n) in nodes.iter().enumerate() {
            for c in n["children"].as_array().into_iter().flatten().filter_map(index).filter(|c| *c < nodes.len()) {
                out[c] = Some(i);
            }
        }
        out
    }
    fn chain(parents: &[Option<usize>], from: usize) -> Vec<usize> {
        let up = std::iter::successors(Some(from), |&i| parents.get(i).copied().flatten());
        up.take(parents.len() + 1).collect()
    }
    fn nodes(&mut self) {
        let nodes = self.list("nodes");
        let parents = self.parents();
        let mut seen = BTreeSet::new();
        for (i, n) in nodes.iter().enumerate() {
            let at = format!("/nodes/{i}");
            for c in n["children"].as_array().into_iter().flatten() {
                match index(c).filter(|c| *c < nodes.len()) {
                    Some(c) if seen.insert(c) => {}
                    Some(c) => self.say(Error, "NODE_PARENT_OVERRIDE", &at, format!("Node {c} hangs on two nodes.")),
                    None => self.say(Error, "UNRESOLVED_REFERENCE", &at, "A child is not there."),
                }
            }
            if Self::chain(&parents, i).len() > nodes.len() {
                self.say(Error, "NODE_LOOP", &at, "The node hangs on itself.");
            }
            if n["children"].as_array().is_some_and(Vec::is_empty) {
                self.say(Error, "EMPTY_ENTITY", format!("{at}/children"), "A list may not be empty.");
            }
            if let Some(q) = n["rotation"].as_array() {
                let q: Vec<f64> = q.iter().filter_map(Value::as_f64).collect();
                if q.len() != 4 || (length(&q) - 1.).abs() > 5e-4 {
                    self.say(Error, "ROTATION_NON_UNIT", &at, "The rotation is not of length one.");
                }
            }
            if let Some(m) = index(&n["mesh"]) {
                self.used.insert(("meshes", m));
                let mesh = &self.doc["meshes"][m];
                let skinned = mesh["primitives"].as_array().is_some_and(|p| p.iter().all(|p| !p["attributes"]["JOINTS_0"].is_null()));
                if mesh.is_null() {
                    self.say(Error, "UNRESOLVED_REFERENCE", &at, format!("There is no mesh {m}."));
                } else if skinned && n["skin"].is_null() {
                    self.say(Warning, "NODE_SKINNED_MESH_WITHOUT_SKIN", &at, "The mesh has weights and the node no skin.");
                } else if !skinned && !n["skin"].is_null() {
                    self.say(Error, "NODE_SKIN_WITH_NON_SKINNED_MESH", &at, "The node has a skin and its mesh no weights.");
                }
            }
            if let Some(s) = index(&n["skin"]) {
                self.used.insert(("skins", s));
                if parents[i].is_some() {
                    self.say(Warning, "NODE_SKINNED_MESH_NON_ROOT", &at, "A skinned mesh ignores the nodes above it.");
                }
                if ["translation", "rotation", "scale"].iter().any(|k| !n[*k].is_null()) {
                    self.say(Warning, "NODE_SKINNED_MESH_LOCAL_TRANSFORMS", &at, "A skinned mesh ignores its own transform.");
                }
            }
        }
        // Cheaper versions of a node stand beside the scene.
        for (i, n) in nodes.iter().enumerate() {
            for k in n["extensions"]["MSFT_lod"]["ids"].as_array().into_iter().flatten() {
                match index(k).filter(|k| *k < nodes.len() && *k != i) {
                    Some(k) => {
                        self.used.insert(("nodes", k));
                    }
                    None => self.say(Error, "UNRESOLVED_REFERENCE", format!("/nodes/{i}/extensions/MSFT_lod"), "A level is not there."),
                }
            }
        }
        for (i, scene) in self.list("scenes").iter().enumerate() {
            for n in scene["nodes"].as_array().into_iter().flatten().filter_map(index) {
                match parents.get(n) {
                    None => self.say(Error, "UNRESOLVED_REFERENCE", format!("/scenes/{i}"), format!("There is no node {n}.")),
                    Some(Some(_)) => self.say(Error, "SCENE_NON_ROOT_NODE", format!("/scenes/{i}"), format!("Node {n} hangs on another node.")),
                    _ => {}
                }
            }
        }
        for i in self.list("scenes").iter().flat_map(|s| s["nodes"].as_array().cloned().unwrap_or_default()).filter_map(|n| index(&n)) {
            for n in (0..nodes.len()).filter(|&n| Self::chain(&parents, n).last() == Some(&i)) {
                self.used.insert(("nodes", n));
            }
        }
    }
    fn skins(&mut self) {
        let parents = self.parents();
        for (i, skin) in self.list("skins").iter().enumerate() {
            let at = format!("/skins/{i}");
            let joints: Vec<usize> = skin["joints"].as_array().into_iter().flatten().filter_map(index).collect();
            if joints.is_empty() || joints.iter().any(|j| *j >= parents.len()) {
                self.say(Error, "UNRESOLVED_REFERENCE", &at, "The skin has no joints, or one that is not there.");
                continue;
            }
            let shared = joints.iter().map(|&j| Self::chain(&parents, j).into_iter().collect::<BTreeSet<_>>()).reduce(|a, b| &a & &b).unwrap();
            if shared.is_empty() {
                self.say(Error, "SKIN_NO_COMMON_ROOT", &at, "The joints do not hang on one node.");
            } else if index(&skin["skeleton"]).is_some_and(|s| !shared.contains(&s)) {
                self.say(Error, "SKIN_SKELETON_INVALID", &at, "The skeleton node is not above every joint.");
            }
            if !skin["inverseBindMatrices"].is_null()
                && let Some(x) = self.numbers(&skin["inverseBindMatrices"], "skin", None)
            {
                if !x.is(16, &[FLOAT]) {
                    self.say(Error, "SKIN_IBM_INVALID_FORMAT", &at, "Bind matrices are 4 by 4 floats.");
                } else if x.count() < joints.len() {
                    self.say(Error, "INVALID_IBM_ACCESSOR_COUNT", &at, "There are fewer bind matrices than joints.");
                } else if x.rows().any(|m| [m[3], m[7], m[11], m[15]] != [0., 0., 0., 1.]) {
                    self.say(Error, "ACCESSOR_INVALID_IBM", &at, "The last row of a bind matrix has to be 0, 0, 0, 1.");
                }
            }
            for (k, n) in self.list("nodes").iter().enumerate().filter(|(_, n)| index(&n["skin"]) == Some(i)) {
                let primitives = self.doc["meshes"][index(&n["mesh"]).unwrap_or(usize::MAX)]["primitives"].as_array().cloned().unwrap_or_default();
                for p in primitives {
                    if let Some(x) = self.numbers(&p["attributes"]["JOINTS_0"], "vertices", Some(34962))
                        && x.x.iter().any(|&j| j as usize >= joints.len())
                    {
                        self.say(Error, "ACCESSOR_JOINTS_INDEX_OOB", format!("/nodes/{k}"), "A vertex names a joint that the skin does not have.");
                    }
                }
            }
        }
    }
    fn animations(&mut self) {
        let nodes = self.list("nodes");
        for (i, clip) in self.list("animations").iter().enumerate() {
            let samplers = clip["samplers"].as_array().cloned().unwrap_or_default();
            let channels = clip["channels"].as_array().cloned().unwrap_or_default();
            if channels.is_empty() || samplers.is_empty() {
                self.say(Error, "EMPTY_ENTITY", format!("/animations/{i}"), "A clip needs a channel and a sampler.");
            }
            let mut targets = BTreeSet::new();
            for (k, c) in channels.iter().enumerate() {
                let at = format!("/animations/{i}/channels/{k}");
                let (Some(s), Some(n)) = (index(&c["sampler"]).and_then(|s| samplers.get(s)), index(&c["target"]["node"]).filter(|n| *n < nodes.len())) else {
                    self.say(Error, "UNRESOLVED_REFERENCE", at, "The channel's sampler or node is not there.");
                    continue;
                };
                let path = c["target"]["path"].as_str().unwrap_or_default();
                if !targets.insert((n, path.to_owned())) {
                    self.say(Error, "ANIMATION_DUPLICATE_TARGETS", &at, "Two channels move the same thing.");
                }
                if !nodes[n]["skin"].is_null() {
                    self.say(Warning, "ANIMATION_CHANNEL_TARGET_NODE_SKIN", &at, "Moving a skinned mesh's node does nothing.");
                }
                let (Some(times), Some(out)) = (self.numbers(&s["input"], "times", None), self.numbers(&s["output"], "keys", None)) else { continue };
                if !times.is(1, &[FLOAT]) {
                    self.say(Error, "ANIMATION_SAMPLER_INPUT_ACCESSOR_INVALID_FORMAT", &at, "Times are single floats.");
                }
                if !times.bounds {
                    self.say(Error, "ANIMATION_SAMPLER_INPUT_ACCESSOR_WITHOUT_BOUNDS", &at, "Times need min and max.");
                }
                if times.x[0] < 0. {
                    self.say(Error, "ACCESSOR_ANIMATION_INPUT_NEGATIVE", &at, "A time is below zero.");
                }
                if times.x.windows(2).any(|w| w[0] >= w[1]) {
                    self.say(Error, "ACCESSOR_ANIMATION_INPUT_NON_INCREASING", &at, "The times do not rise.");
                }
                let shapes = nodes[n]["mesh"].as_u64().and_then(|m| self.doc["meshes"][m as usize]["primitives"][0]["targets"].as_array().map(Vec::len));
                // Those on either side of a cubic key say how it is passed.
                let cubic = s["interpolation"] == "CUBICSPLINE";
                let width = match path { "rotation" => 4, "weights" => 1, _ => 3 };
                let known = ["translation", "rotation", "scale"].contains(&path) || path == "weights" && shapes.is_some();
                let each = if path == "weights" { shapes.unwrap_or(1) } else { 1 } * if cubic { 3 } else { 1 };
                if !known || !out.is(width, &[FLOAT]) {
                    self.say(Error, "ANIMATION_SAMPLER_OUTPUT_ACCESSOR_INVALID_FORMAT", &at, format!("The keys do not suit {path}."));
                } else if path == "rotation" && !cubic && out.rows().any(|q| (length(q) - 1.).abs() > 5e-4) {
                    self.say(Error, "ACCESSOR_ANIMATION_SAMPLER_OUTPUT_NON_NORMALIZED_QUATERNION", &at, "A rotation is not of length one.");
                }
                if out.count() != times.count() * each {
                    self.say(Error, "ANIMATION_SAMPLER_OUTPUT_ACCESSOR_INVALID_COUNT", &at, "The keys do not match the times.");
                }
            }
        }
    }
    fn materials(&mut self) {
        let textures = self.list("textures");
        for (i, m) in self.list("materials").iter().enumerate() {
            let at = format!("/materials/{i}");
            let pbr = &m["pbrMetallicRoughness"];
            for t in [&pbr["baseColorTexture"], &pbr["metallicRoughnessTexture"], &m["normalTexture"], &m["occlusionTexture"], &m["emissiveTexture"]] {
                match index(&t["index"]) {
                    Some(t) if t < textures.len() => {
                        self.used.insert(("textures", t));
                    }
                    Some(t) => self.say(Error, "UNRESOLVED_REFERENCE", &at, format!("There is no texture {t}.")),
                    None => {}
                }
            }
            let factors = [&pbr["baseColorFactor"], &m["emissiveFactor"]].into_iter().filter_map(Value::as_array).flatten();
            if factors.chain([&pbr["metallicFactor"], &pbr["roughnessFactor"]]).filter_map(Value::as_f64).any(|x| !(0. ..=1.).contains(&x)) {
                self.say(Error, "VALUE_NOT_IN_RANGE", &at, "A factor is outside 0 to 1.");
            }
            for name in m["extensions"].as_object().into_iter().flatten().map(|e| e.0) {
                if !self.doc["extensionsUsed"].as_array().is_some_and(|u| u.iter().any(|x| x == name)) {
                    self.say(Error, "UNDECLARED_EXTENSION", &at, format!("{name} is not in extensionsUsed."));
                }
            }
        }
        for (i, t) in textures.iter().enumerate() {
            match index(&t["source"]).filter(|s| !self.doc["images"][*s].is_null()) {
                Some(s) => {
                    self.used.insert(("images", s));
                }
                None => self.say(Error, "UNRESOLVED_REFERENCE", format!("/textures/{i}"), "The texture has no image."),
            }
        }
        for (i, image) in self.list("images").iter().enumerate() {
            let at = format!("/images/{i}");
            let Some(view) = index(&image["bufferView"]) else {
                self.say(Warning, "URI_GLB", at, "The image is outside the file.");
                continue;
            };
            if self.views.insert(view, "image").is_some_and(|old| old != "image") {
                self.say(Error, "BUFFER_VIEW_TARGET_OVERRIDE", &at, "An image shares its buffer view.");
            }
            let v = &self.doc["bufferViews"][view];
            let from = index(&v["byteOffset"]).unwrap_or(0);
            let bytes = self.bin.get(from..from + index(&v["byteLength"]).unwrap_or(0)).unwrap_or_default();
            if image["mimeType"] != "image/png" || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                self.say(Error, "IMAGE_MIME_TYPE_INVALID", at, "The image is not the PNG it is said to be.");
                continue;
            }
            let mut reader = match png::Decoder::new(std::io::Cursor::new(bytes)).read_info() {
                Ok(r) => r,
                Err(e) => {
                    self.say(Error, "IMAGE_DATA_INVALID", at, e.to_string());
                    continue;
                }
            };
            let (w, h) = (reader.info().width, reader.info().height);
            let mut rows = 0;
            while let Ok(Some(_)) = reader.next_row() {
                rows += 1;
            }
            if rows < h {
                self.say(Error, "IMAGE_UNEXPECTED_EOS", &at, format!("Only {rows} of {h} rows can be read."));
            }
            if !w.is_power_of_two() || !h.is_power_of_two() {
                self.say(Information, "IMAGE_NPOT_DIMENSIONS", at, format!("{w} by {h} is no power of two."));
            }
        }
    }
    fn unused(&mut self) {
        self.used.extend(self.accessors.keys().map(|&i| ("accessors", i)));
        self.used.extend(self.views.keys().map(|&i| ("bufferViews", i)));
        for kind in ["accessors", "bufferViews", "images", "materials", "meshes", "nodes", "skins", "textures"] {
            for i in 0..self.list(kind).len() {
                if !self.used.contains(&(kind, i)) {
                    self.say(Information, "UNUSED_OBJECT", format!("/{kind}/{i}"), "Nothing uses it.");
                }
            }
        }
    }
}
