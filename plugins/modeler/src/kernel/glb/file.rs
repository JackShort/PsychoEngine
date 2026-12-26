//! The container: typed arrays in one binary chunk and the JSON around them.
//! Layout follows the glTF 2.0 specification, sections 3.6 and 4.4.
use crate::kernel::fault::{Fault, Result};
use serde_json::{Map, Value, json};

const FLOAT: u32 = 5126;
const ARRAY: u32 = 34962;
const ELEMENTS: u32 = 34963;

#[derive(Default)]
pub struct File {
    bytes: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
    pub nodes: Vec<Value>,
    pub meshes: Vec<Value>,
    pub materials: Vec<Value>,
    pub textures: Vec<Value>,
    pub images: Vec<Value>,
    pub skins: Vec<Value>,
    pub animations: Vec<Value>,
    pub extensions: Vec<&'static str>,
    pub portable: bool,
}

/// The shortest decimal that reads back as the same 32-bit float.
pub fn number(x: f64) -> Value {
    let x = x as f32 + 0.;
    json!(x.to_string().parse::<f64>().unwrap_or(0.))
}
pub fn numbers<const N: usize>(x: [f64; N]) -> Value {
    x.into_iter().map(number).collect()
}

impl File {
    fn view(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        while !self.bytes.len().is_multiple_of(4) {
            self.bytes.push(0);
        }
        let mut view = json!({"buffer": 0, "byteOffset": self.bytes.len(), "byteLength": bytes.len()});
        if let Some(t) = target {
            view["target"] = json!(t);
        }
        self.bytes.extend_from_slice(bytes);
        self.views.push(view);
        self.views.len() - 1
    }
    fn accessor(&mut self, view: usize, component: u32, count: usize, kind: &str) -> usize {
        self.accessors.push(json!({"bufferView": view, "componentType": component, "count": count, "type": kind}));
        self.accessors.len() - 1
    }
    /// Floats that are not vertices. `range` adds the least and greatest, which
    /// key times need.
    pub fn floats(&mut self, x: &[f32], kind: &str, range: bool) -> usize {
        self.put(x, kind, range, None)
    }
    pub fn vertices(&mut self, x: &[f32], kind: &str, range: bool) -> usize {
        self.put(x, kind, range, Some(ARRAY))
    }
    fn put(&mut self, x: &[f32], kind: &str, range: bool, target: Option<u32>) -> usize {
        let width = match kind {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "MAT4" => 16,
            _ => 4,
        };
        let bytes: Vec<u8> = x.iter().flat_map(|x| x.to_le_bytes()).collect();
        let view = self.view(&bytes, target);
        let i = self.accessor(view, FLOAT, x.len() / width, kind);
        if range {
            let edge = |f: fn(f32, f32) -> f32, from: f32| -> Value {
                (0..width)
                    .map(|k| number(f64::from(x.iter().skip(k).step_by(width).fold(from, |a, &b| f(a, b)))))
                    .collect()
            };
            self.accessors[i]["min"] = edge(f32::min, f32::INFINITY);
            self.accessors[i]["max"] = edge(f32::max, f32::NEG_INFINITY);
        }
        i
    }
    /// In the smallest type that holds them. The largest value of each type
    /// restarts a strip, so it is never used.
    pub fn indices(&mut self, x: &[u32]) -> usize {
        let most = x.iter().copied().max().unwrap_or(0);
        let (component, bytes): (u32, Vec<u8>) = if most < 0xff {
            (5121, x.iter().map(|&i| i as u8).collect())
        } else if most < 0xffff {
            (5123, x.iter().flat_map(|&i| (i as u16).to_le_bytes()).collect())
        } else {
            (5125, x.iter().flat_map(|i| i.to_le_bytes()).collect())
        };
        let view = self.view(&bytes, Some(ELEMENTS));
        self.accessor(view, component, x.len(), "SCALAR")
    }
    /// Four joints for each vertex, in bytes when there are few bones.
    pub fn joints(&mut self, x: &[[u16; 4]]) -> usize {
        let small = x.iter().flatten().all(|&j| j < 256);
        let (component, bytes): (u32, Vec<u8>) = if small {
            (5121, x.iter().flatten().map(|&j| j as u8).collect())
        } else {
            (5123, x.iter().flatten().flat_map(|j| j.to_le_bytes()).collect())
        };
        let view = self.view(&bytes, Some(ARRAY));
        self.accessor(view, component, x.len(), "VEC4")
    }
    /// Four shares of 255 for each vertex: weights, or a tint.
    pub fn weights(&mut self, x: &[[u8; 4]]) -> usize {
        let view = self.view(x.as_flattened(), Some(ARRAY));
        let i = self.accessor(view, 5121, x.len(), "VEC4");
        self.accessors[i]["normalized"] = json!(true);
        i
    }
    /// The same with 16 bits for each share.
    pub fn shares(&mut self, bytes: &[u8], count: usize) -> usize {
        let view = self.view(bytes, Some(ARRAY));
        let i = self.accessor(view, 5123, count, "VEC4");
        self.accessors[i]["normalized"] = json!(true);
        i
    }
    pub fn image(&mut self, png: &[u8]) -> usize {
        let view = self.view(png, None);
        self.images.push(json!({"bufferView": view, "mimeType": "image/png"}));
        self.images.len() - 1
    }
    pub fn extension(&mut self, name: &'static str) {
        if !self.extensions.contains(&name) {
            self.extensions.push(name);
        }
    }

    pub fn finish(mut self, roots: &[usize], name: &str, info: Value) -> Result<Vec<u8>> {
        while !self.bytes.len().is_multiple_of(4) {
            self.bytes.push(0);
        }
        let mut scene = json!({"nodes": roots});
        if !name.is_empty() {
            scene["name"] = json!(name);
        }
        let mut doc = Map::new();
        doc.insert("asset".into(), json!({"version": "2.0", "generator": "PsychoEngine modeler"}));
        doc.insert("scene".into(), json!(0));
        doc.insert("scenes".into(), json!([scene]));
        self.extensions.sort_unstable();
        if !self.extensions.is_empty() {
            doc.insert("extensionsUsed".into(), json!(self.extensions));
        }
        // glTF does not allow empty lists.
        for (key, list) in [
            ("nodes", self.nodes),
            ("meshes", self.meshes),
            ("materials", self.materials),
            ("textures", self.textures),
            ("images", self.images),
            ("skins", self.skins),
            ("animations", self.animations),
            ("accessors", self.accessors),
            ("bufferViews", self.views),
        ] {
            if !list.is_empty() {
                doc.insert(key.into(), Value::Array(list));
            }
        }
        doc.insert("buffers".into(), json!([{"byteLength": self.bytes.len()}]));
        doc.insert("extras".into(), json!({"modeler": info}));
        container(&Value::Object(doc), &self.bytes)
    }
}

/// A GLB from its text and its bytes, both filled up to whole words.
pub fn container(doc: &Value, bytes: &[u8]) -> Result<Vec<u8>> {
    let fail = |e: serde_json::Error| Fault::new("export_failed", e.to_string());
    let mut text = serde_json::to_vec(doc).map_err(fail)?;
    text.resize(text.len().next_multiple_of(4), b' ');
    let long = bytes.len().next_multiple_of(4);
    let total = 12 + 8 + text.len() + 8 + long;
    let size = |n: usize| {
        u32::try_from(n).map_err(|_| {
            Fault::new("export_too_large", "The file would be over 4 GB.").fix("Use fewer triangles or smaller textures.")
        })
    };
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend(2u32.to_le_bytes());
    out.extend(size(total)?.to_le_bytes());
    out.extend(size(text.len())?.to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend(text);
    out.extend(size(long)?.to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend(bytes);
    out.resize(total, 0);
    Ok(out)
}
