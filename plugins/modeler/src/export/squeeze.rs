//! A smaller file: numbers in as few bits as their use needs, packed as
//! `EXT_meshopt_compression` says. A program has to know that extension and
//! `KHR_mesh_quantization` to open the file, so nobody gets one unasked.
//!
//! Positions stay floats where they were, so no node, joint or clip changes.
//! They lose the bits below `NEAR`, which packs nearly as well as whole
//! numbers would, without a scale of its own for each mesh.
use crate::kernel::parcel::{Packed, Parcel, index};
use anyhow::{Context, Result, ensure};
use meshopt::ffi;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const NAME: &str = "EXT_meshopt_compression";
const QUANTIZED: &str = "KHR_mesh_quantization";
/// Metres that a point may move, or this share of the size of its mesh if
/// that is less.
const NEAR: f32 = 5e-5;
const SHARE: f32 = 1. / 16_384.;
/// Sides of an image that a texture coordinate may move: a sixteenth of a
/// texel at 4096.
const TEXEL: f32 = 1. / 65_536.;
/// Bits for each of the two numbers that a direction becomes, and for those
/// of a turn.
const DIRECTION: i32 = 10;
const TURN: i32 = 14;
/// Bytes of text that a packed view costs.
const TEXT: usize = 170;

/// Elements of one kind in the order of the file.
struct Row {
    bytes: Vec<u8>,
    stride: usize,
}
/// What takes the place of an accessor's numbers.
struct Low {
    /// As the packer takes them, and as a reader gets them.
    stored: Row,
    read: Vec<u8>,
    filter: Option<&'static str>,
    /// The new component type, for whole numbers that stand for fractions.
    kind: Option<u32>,
}

/// Pack all that gets smaller by it. Answers with the most that a point moves.
pub fn squeeze(p: &mut Parcel) -> Result<f64> {
    let mut uses: BTreeMap<usize, usize> = BTreeMap::new();
    let prims: Vec<Value> = p.list("meshes").iter().flat_map(|m| m["primitives"].as_array().cloned().unwrap_or_default()).collect();
    for i in prims.iter().flat_map(accessors) {
        *uses.entry(i.1).or_default() += 1;
    }
    let mut done = BTreeSet::new();
    let mut error = 0f32;
    for prim in &prims {
        // Points and triangles in the order that a graphics card likes also
        // pack best. Whatever two primitives share keeps its order.
        let alone = accessors(prim).iter().all(|a| uses[&a.1] == 1);
        let order = if alone { reorder(p, prim)? } else { None };
        for (name, i) in accessors(prim) {
            if !done.insert(i) || name == "indices" {
                continue;
            }
            let row = order.as_ref().map_or_else(|| row(p, i), |o| permuted(p, i, o))?;
            let count = row.bytes.len() / row.stride;
            let low = match name.as_str() {
                "POSITION" | "shape POSITION" => {
                    let x = floats(&row.bytes);
                    let size = x.iter().fold(0f32, |a, b| a.max(b.abs()));
                    let (low, off) = trimmed(&row, NEAR.min(size * SHARE));
                    error = error.max(off);
                    low
                }
                _ if name.starts_with("TEXCOORD") => trimmed(&row, TEXEL).0,
                "NORMAL" | "TANGENT" if row.stride >= 12 => directions(&row),
                "shape NORMAL" | "shape TANGENT" | "_FLOW" => trimmed(&row, 1. / 512.).0,
                _ => Low { read: row.bytes.clone(), stored: row, filter: None, kind: None },
            };
            put(p, i, count, low, true)?;
        }
        if !prim["indices"].is_null() && alone {
            indices(p, prim, order.as_deref())?;
        }
    }
    clips(p, &mut done)?;
    if !p.packed.is_empty() {
        p.require(NAME);
    }
    Ok(f64::from(error))
}

/// The accessors of a primitive with what they are.
fn accessors(p: &Value) -> Vec<(String, usize)> {
    let of = |m: &Value, shape: &str| -> Vec<(String, usize)> { m.as_object().into_iter().flatten().filter_map(|(k, v)| Some((format!("{shape}{k}"), index(v)?))).collect() };
    let mut out = of(&p["attributes"], "");
    out.extend(p["targets"].as_array().into_iter().flatten().flat_map(|t| of(t, "shape ")));
    out.extend(index(&p["indices"]).map(|i| ("indices".into(), i)));
    out
}
fn row(p: &Parcel, i: usize) -> Result<Row> {
    let a = &p.list("accessors")[i];
    let (view, one, step) = p.span(a).context("an accessor without a view")?;
    ensure!(one == step && a["byteOffset"].as_u64().unwrap_or(0) == 0, "accessor {i} shares its view");
    Ok(Row { bytes: p.views[view].clone(), stride: one })
}
fn permuted(p: &Parcel, i: usize, order: &[u32]) -> Result<Row> {
    let old = row(p, i)?;
    let count = order.iter().filter(|x| **x != u32::MAX).count();
    let mut bytes = vec![0; count * old.stride];
    for (from, &to) in old.bytes.chunks_exact(old.stride).zip(order).filter(|x| *x.1 != u32::MAX) {
        bytes[to as usize * old.stride..][..old.stride].copy_from_slice(from);
    }
    Ok(Row { bytes, stride: old.stride })
}
/// Sort the triangles of a primitive, and answer with the new place of each
/// vertex.
fn reorder(p: &mut Parcel, prim: &Value) -> Result<Option<Vec<u32>>> {
    let (Some(i), Some(count)) = (index(&prim["indices"]), index(&prim["attributes"]["POSITION"]).and_then(|a| index(&p.list("accessors")[a]["count"]))) else { return Ok(None) };
    let list = p.whole(&prim["indices"]).context("no indices")?;
    let list = meshopt::optimize_vertex_cache(&list, count);
    let order = meshopt::optimize_vertex_fetch_remap(&list, count);
    let (view, ..) = p.span(&p.list("accessors")[i]).context("no indices")?;
    p.views[view] = list.iter().flat_map(|i| i.to_le_bytes()).collect();
    p.doc["accessors"][i]["componentType"] = json!(5125);
    Ok(Some(order))
}
fn indices(p: &mut Parcel, prim: &Value, order: Option<&[u32]>) -> Result<()> {
    let Some(i) = index(&prim["indices"]) else { return Ok(()) };
    let old = p.whole(&prim["indices"]).context("no indices")?;
    let list: Vec<u32> = order.map_or_else(|| old.clone(), |o| old.iter().map(|&i| o[i as usize]).collect());
    let count = list.iter().max().map_or(0, |m| *m as usize + 1);
    let small = count < 0xffff;
    let plain: Vec<u8> = if small { list.iter().flat_map(|&i| (i as u16).to_le_bytes()).collect() } else { list.iter().flat_map(|i| i.to_le_bytes()).collect() };
    let packed = meshopt::encode_index_buffer(&list, count)?;
    let (view, ..) = p.span(&p.list("accessors")[i]).context("no indices")?;
    p.doc["accessors"][i]["componentType"] = json!(if small { 5123 } else { 5125 });
    let stride = if small { 2 } else { 4 };
    if packed.len() + TEXT < plain.len() {
        let how = json!({"byteStride": stride, "count": list.len(), "mode": "TRIANGLES"});
        p.packed.insert(view, Packed { extension: NAME, how, length: plain.len() });
        p.views[view] = packed;
    } else {
        p.views[view] = plain;
    }
    Ok(())
}

fn floats(bytes: &[u8]) -> Vec<f32> {
    bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
}
/// Floats that are off by no more than `most`, in the fewest bits.
fn trimmed(row: &Row, most: f32) -> (Low, f32) {
    let x = floats(&row.bytes);
    let count = row.bytes.len() / row.stride;
    for bits in 8..=24 {
        let mut stored = vec![0u32; x.len()];
        // SAFETY: both lists have `count` rows of `stride` bytes, and floats
        // and words are aligned alike.
        unsafe { ffi::meshopt_encodeFilterExp(stored.as_mut_ptr().cast(), count, row.stride, bits, x.as_ptr(), ffi::meshopt_EncodeExpMode_meshopt_EncodeExpSharedComponent) };
        let mut read = stored.clone();
        // SAFETY: the filter works in place on the same rows.
        unsafe { ffi::meshopt_decodeFilterExp(read.as_mut_ptr().cast(), count, row.stride) };
        let off = x.iter().zip(&read).map(|(a, b)| (a - f32::from_bits(*b)).abs()).fold(0., f32::max);
        if off <= most {
            let bytes = |x: &[u32]| x.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
            return (Low { stored: Row { bytes: bytes(&stored), stride: row.stride }, read: bytes(&read), filter: Some("EXPONENTIAL"), kind: None }, off);
        }
    }
    (Low { read: row.bytes.clone(), stored: Row { bytes: row.bytes.clone(), stride: row.stride }, filter: None, kind: None }, 0.)
}
/// Unit vectors as points on an octahedron, after Meyer and others, "On
/// Floating-Point Normal Vectors" (2010).
fn directions(row: &Row) -> Low {
    let width = row.stride / 4;
    let four: Vec<f32> = floats(&row.bytes).chunks_exact(width).flat_map(|v| [v[0], v[1], v[2], v.get(3).copied().unwrap_or(0.)]).collect();
    whole(&four, "OCTAHEDRAL", |to, count, from| {
        // SAFETY: four floats in and four shorts out for each of `count`.
        unsafe { ffi::meshopt_encodeFilterOct(to, count, 8, DIRECTION, from) }
    }, ffi::meshopt_decodeFilterOct)
}
fn whole(four: &[f32], name: &'static str, encode: impl Fn(*mut std::ffi::c_void, usize, *const f32), decode: unsafe extern "C" fn(*mut std::ffi::c_void, usize, usize)) -> Low {
    let mut stored = vec![0i16; four.len()];
    encode(stored.as_mut_ptr().cast(), four.len() / 4, four.as_ptr());
    let mut read = stored.clone();
    // SAFETY: rows of four shorts, in place.
    unsafe { decode(read.as_mut_ptr().cast(), four.len() / 4, 8) };
    let bytes = |x: &[i16]| x.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
    Low { stored: Row { bytes: bytes(&stored), stride: 8 }, read: bytes(&read), filter: Some(name), kind: Some(5122) }
}

/// Put new numbers in the place of an accessor's, packed if that is smaller.
fn put(p: &mut Parcel, i: usize, count: usize, low: Low, vertices: bool) -> Result<()> {
    let (view, ..) = p.span(&p.list("accessors")[i]).context("an accessor without a view")?;
    let a = &mut p.doc["accessors"][i];
    a["count"] = json!(count);
    if a["min"].is_array() && low.kind.is_none() && low.filter.is_some() {
        let (x, width) = (floats(&low.read), low.stored.stride / 4);
        let edge = |best: fn(f32, f32) -> f32| -> Value { (0..width).map(|k| crate::kernel::glb::number(f64::from(x.iter().skip(k).step_by(width).copied().reduce(best).unwrap_or(0.)))).collect() };
        (a["min"], a["max"]) = (edge(f32::min), edge(f32::max));
    }
    if let Some(kind) = low.kind {
        a["componentType"] = json!(kind);
        a["normalized"] = json!(true);
        if vertices {
            p.doc["bufferViews"][view]["byteStride"] = json!(low.stored.stride);
            p.require(QUANTIZED);
        }
    }
    let stride = low.stored.stride;
    let packed = if stride.is_multiple_of(4) { encode(&low.stored.bytes, count, stride)? } else { low.read.clone() };
    if packed.len() + TEXT < low.read.len() {
        let mut how = json!({"byteStride": stride, "count": count, "mode": "ATTRIBUTES"});
        if let Some(f) = low.filter {
            how["filter"] = json!(f);
        }
        p.packed.insert(view, Packed { extension: NAME, how, length: low.read.len() });
        if vertices {
            p.doc["bufferViews"][view]["byteStride"] = json!(stride);
        }
        p.views[view] = packed;
    } else {
        p.views[view] = low.read;
    }
    Ok(())
}
fn encode(bytes: &[u8], count: usize, stride: usize) -> Result<Vec<u8>> {
    ensure!(bytes.len() == count * stride, "rows of another length");
    // SAFETY: the bound is for these rows, and the encoder tells what it used.
    // The extension takes version 0 of the format.
    unsafe {
        let mut out = vec![0; ffi::meshopt_encodeVertexBufferBound(count, stride)];
        let n = ffi::meshopt_encodeVertexBufferLevel(out.as_mut_ptr(), out.len(), bytes.as_ptr().cast(), count, stride, 2, 0);
        ensure!(n > 0 || count == 0, "the numbers cannot be packed");
        out.truncate(n);
        Ok(out)
    }
}

/// Keys of clips. Times stay exact.
fn clips(p: &mut Parcel, done: &mut BTreeSet<usize>) -> Result<()> {
    let list = p.list("animations").to_vec();
    for (clip, c) in list.iter().flat_map(|a| a["channels"].as_array().into_iter().flatten().map(move |c| (a, c))) {
        let s = &clip["samplers"][index(&c["sampler"]).unwrap_or(0)];
        let path = c["target"]["path"].as_str().unwrap_or_default();
        for (key, i) in ["input", "output"].into_iter().filter_map(|k| Some((k, index(&s[k])?))) {
            if !done.insert(i) {
                continue;
            }
            let row = row(p, i)?;
            let count = row.bytes.len() / row.stride;
            let low = match path {
                "rotation" if key == "output" && s["interpolation"] != "CUBICSPLINE" => whole(&floats(&row.bytes), "QUATERNION", |to, count, from| {
                    // SAFETY: four floats in and four shorts out for each.
                    unsafe { ffi::meshopt_encodeFilterQuat(to, count, 8, TURN, from) }
                }, ffi::meshopt_decodeFilterQuat),
                "translation" if key == "output" => trimmed(&row, NEAR).0,
                "scale" | "weights" if key == "output" => trimmed(&row, 1e-4).0,
                _ => Low { read: row.bytes.clone(), stored: row, filter: None, kind: None },
            };
            put(p, i, count, low, false)?;
        }
    }
    Ok(())
}
