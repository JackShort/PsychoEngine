//! A finished GLB taken apart. What comes after the writing (smaller images,
//! tangents, the account of what is in it) works on the file itself, so it is
//! the same for a model from a recipe and for one from anywhere else, and it
//! tells what a reader finds, not what the writer meant.
//!
//! It takes files as this kernel writes them: one buffer, no sparse accessors.
mod images;
mod receipt;
mod tangents;
#[cfg(test)]
mod tests;

pub use images::Shrunk;
pub use receipt::{Cost, Picture, Receipt};

use crate::kernel::{
    fault::{Fault, Result},
    glb::container,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub struct Parcel {
    pub doc: Value,
    /// The bytes of each buffer view.
    pub views: Vec<Vec<u8>>,
    /// Views that are stored in another form than they are read in, all by
    /// one extension.
    pub packed: BTreeMap<usize, Packed>,
}
/// How a view is packed. `views` then has the packed bytes.
#[derive(Clone, Debug)]
pub struct Packed {
    pub extension: &'static str,
    /// What the extension says of it, beside where it lies.
    pub how: Value,
    /// Bytes once it is unpacked.
    pub length: usize,
}

/// Numbers of an accessor, row by row. Normalized integers are fractions.
pub struct Table {
    pub x: Vec<f32>,
    pub width: usize,
}
impl Table {
    pub fn rows<const N: usize>(&self) -> impl Iterator<Item = [f32; N]> + '_ {
        self.x.chunks_exact(self.width).map(|r| std::array::from_fn(|k| r.get(k).copied().unwrap_or(0.)))
    }
}

pub fn index(v: &Value) -> Option<usize> {
    v.as_u64().and_then(|x| usize::try_from(x).ok())
}
fn broken(what: &str) -> Box<Fault> {
    Fault::new("export_broken", format!("The file cannot be taken apart: {what}."))
}

impl Parcel {
    pub fn open(file: &[u8]) -> Result<Self> {
        let word = |at: usize| file.get(at..at + 4).and_then(|b| b.try_into().ok()).map(|b| u32::from_le_bytes(b) as usize);
        let text = word(12).and_then(|n| file.get(20..20 + n)).filter(|_| file.starts_with(b"glTF")).ok_or_else(|| broken("it is not a GLB"))?;
        let doc: Value = serde_json::from_slice(text).map_err(|e| broken(&e.to_string()))?;
        let bytes = file.get(28 + text.len()..).unwrap_or_default();
        let list = doc["bufferViews"].as_array().map_or(&[][..], Vec::as_slice);
        let view = |v: &Value| {
            let from = index(&v["byteOffset"]).unwrap_or(0);
            index(&v["byteLength"]).filter(|_| v["buffer"] == 0 && v["extensions"].is_null()).and_then(|n| bytes.get(from..from.checked_add(n)?))
        };
        let views = list.iter().map(|v| view(v).map(<[u8]>::to_vec).ok_or_else(|| broken("a buffer view lies outside of it"))).collect::<Result<_>>()?;
        Ok(Self { doc, views, packed: BTreeMap::new() })
    }

    /// The file again, with the views one after the other.
    pub fn close(&self) -> Result<Vec<u8>> {
        let mut doc = self.doc.clone();
        let mut bytes: Vec<u8> = vec![];
        // What packed views would take, in a buffer that nobody stores.
        let mut absent = 0;
        for (i, view) in self.views.iter().enumerate() {
            bytes.resize(bytes.len().next_multiple_of(4), 0);
            let (at, v) = (bytes.len(), &mut doc["bufferViews"][i]);
            if let Some(p) = self.packed.get(&i) {
                let mut how = p.how.clone();
                how["buffer"] = json!(0);
                how["byteOffset"] = json!(at);
                how["byteLength"] = json!(view.len());
                v["buffer"] = json!(1);
                v["byteOffset"] = json!(absent);
                v["byteLength"] = json!(p.length);
                v["extensions"][p.extension] = how;
                absent = (absent + p.length).next_multiple_of(4);
            } else {
                v["buffer"] = json!(0);
                v["byteOffset"] = json!(at);
                v["byteLength"] = json!(view.len());
            }
            bytes.extend(view);
        }
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        let mut buffers = vec![json!({"byteLength": bytes.len()})];
        if let Some(p) = self.packed.values().next() {
            buffers.push(json!({"byteLength": absent, "extensions": {p.extension: {"fallback": true}}}));
        }
        doc["buffers"] = json!(buffers);
        container(&doc, &bytes)
    }
    /// Say that the file uses an extension, and that a reader has to know it.
    pub fn require(&mut self, name: &str) {
        for key in ["extensionsUsed", "extensionsRequired"] {
            mark(&mut self.doc, key, name);
        }
    }

    pub fn list(&self, key: &str) -> &[Value] {
        self.doc[key].as_array().map_or(&[], Vec::as_slice)
    }
    /// The view of an accessor, its bytes for each element and the bytes from
    /// one to the next.
    pub fn span(&self, accessor: &Value) -> Option<(usize, usize, usize)> {
        let view = index(&accessor["bufferView"])?;
        let one = width(accessor)? * size(accessor)?;
        Some((view, one, index(&self.doc["bufferViews"][view]["byteStride"]).unwrap_or(one)))
    }
    fn raw<T>(&self, i: &Value, read: impl Fn(&[u8], u64, bool) -> T) -> Option<(Vec<T>, usize)> {
        let a = self.list("accessors").get(index(i)?)?;
        let (view, one, step) = self.span(a)?;
        let (from, count) = (index(&a["byteOffset"]).unwrap_or(0), index(&a["count"])?);
        let (part, kind, normalized) = (size(a)?, a["componentType"].as_u64()?, a["normalized"] == true);
        let bytes = self.views.get(view)?;
        let mut out = Vec::with_capacity(count * one / part);
        for k in 0..count {
            out.extend(bytes.get(from + k * step..from + k * step + one)?.chunks_exact(part).map(|b| read(b, kind, normalized)));
        }
        Some((out, one / part))
    }
    pub fn table(&self, accessor: &Value) -> Option<Table> {
        let read = |b: &[u8], kind: u64, normalized: bool| {
            let (x, most) = match (kind, b) {
                (5120, &[a]) => (f32::from(a as i8), 127.),
                (5121, &[a]) => (f32::from(a), 255.),
                (5122, &[a, b]) => (f32::from(i16::from_le_bytes([a, b])), 32767.),
                (5123, &[a, b]) => (f32::from(u16::from_le_bytes([a, b])), 65535.),
                (5126, &[a, b, c, d]) => return f32::from_le_bytes([a, b, c, d]),
                (_, &[a, b, c, d]) => (u32::from_le_bytes([a, b, c, d]) as f32, 1.),
                _ => (0., 1.),
            };
            if normalized { (x / most).max(-1.) } else { x }
        };
        self.raw(accessor, read).map(|(x, width)| Table { x, width })
    }
    /// Whole numbers, such as indices and joints.
    pub fn whole(&self, accessor: &Value) -> Option<Vec<u32>> {
        let read = |b: &[u8], _, _| b.iter().rev().fold(0, |sum, &b| sum << 8 | u32::from(b));
        self.raw(accessor, read).map(|x| x.0)
    }
    /// The triangles of a primitive.
    pub fn triangles(&self, primitive: &Value) -> Option<Vec<[u32; 3]>> {
        let count = index(&self.list("accessors").get(index(&primitive["attributes"]["POSITION"])?)?["count"])? as u32;
        let flat = if primitive["indices"].is_null() { (0..count).collect() } else { self.whole(&primitive["indices"])? };
        flat.iter().all(|&i| i < count).then(|| flat.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect())
    }
    /// More floats for the vertices of a primitive. Answers with the accessor.
    pub fn vertices(&mut self, x: &[f32], kind: &str, width: usize) -> usize {
        let (view, accessor) = (self.views.len(), self.list("accessors").len());
        self.views.push(x.iter().flat_map(|x| x.to_le_bytes()).collect());
        push(&mut self.doc, "bufferViews", json!({"buffer": 0, "byteLength": x.len() * 4, "target": 34962}));
        push(&mut self.doc, "accessors", json!({"bufferView": view, "componentType": 5126, "count": x.len() / width, "type": kind}));
        accessor
    }
}

fn mark(doc: &mut Value, key: &str, name: &str) {
    let mut all: Vec<String> = doc[key].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned)).collect();
    all.push(name.into());
    all.sort_unstable();
    all.dedup();
    doc[key] = json!(all);
}
fn push(doc: &mut Value, key: &str, value: Value) {
    match doc[key].as_array_mut() {
        Some(list) => list.push(value),
        None => doc[key] = json!([value]),
    }
}
fn size(accessor: &Value) -> Option<usize> {
    match accessor["componentType"].as_u64()? {
        5120 | 5121 => Some(1),
        5122 | 5123 => Some(2),
        5125 | 5126 => Some(4),
        _ => None,
    }
}
fn width(accessor: &Value) -> Option<usize> {
    match accessor["type"].as_str()? {
        "SCALAR" => Some(1),
        "VEC2" => Some(2),
        "VEC3" => Some(3),
        "VEC4" => Some(4),
        "MAT4" => Some(16),
        _ => None,
    }
}

/// What an image is for, by the first material that shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Colours, stored as the eye sees them.
    Color,
    Normal,
    /// Numbers that mean what they say.
    Plain,
}
/// A use of a texture: the material, the slot and the image.
pub struct Use {
    pub material: usize,
    pub slot: String,
    pub image: usize,
}
impl Use {
    pub fn role(&self) -> Role {
        match self.slot.as_str() {
            "baseColor" | "emissive" | "diffuse" | "specularColor" | "sheenColor" => Role::Color,
            "normal" | "clearcoatNormal" => Role::Normal,
            _ => Role::Plain,
        }
    }
}
impl Parcel {
    /// Every texture that a material names, also in its extensions and extras.
    pub fn uses(&self) -> Vec<Use> {
        fn walk(v: &Value, name: &str, out: &mut impl FnMut(&str, usize)) {
            match v {
                Value::Object(map) => {
                    if let Some(t) = map.get("index").and_then(index) {
                        out(name, t);
                    }
                    map.iter().for_each(|(k, v)| walk(v, k, out));
                }
                Value::Array(list) => list.iter().for_each(|v| walk(v, name, out)),
                _ => {}
            }
        }
        let mut out = vec![];
        for (material, m) in self.list("materials").iter().enumerate() {
            walk(m, "", &mut |name, t| {
                if let Some(image) = self.list("textures").get(t).and_then(|t| index(&t["source"])) {
                    out.push(Use { material, slot: name.trim_end_matches("Texture").to_owned(), image });
                }
            });
        }
        out
    }
}
