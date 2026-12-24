//! Compressed and quantized glTF geometry, and KTX2 texture references. A
//! document that uses one of the extensions below is rewritten in memory as a
//! plain GLB with one buffer and float geometry, then read by the ordinary
//! validated path. A document that uses none is returned untouched, byte for
//! byte.
use super::*;
use draco_core::{
    DataType, DecodeLimits, DecoderBuffer, FaceIndex, Mesh as DracoMesh, MeshDecoder,
};

const MESHOPT: &str = "EXT_meshopt_compression";
const DRACO: &str = "KHR_draco_mesh_compression";
const QUANTIZED: &str = "KHR_mesh_quantization";
/// A texture extension rather than geometry, but the validating reader rejects
/// it as a required extension and cannot follow its image reference.
const BASISU: &str = "KHR_texture_basisu";
const NAMES: [&str; 4] = [MESHOPT, DRACO, QUANTIZED, BASISU];
/// Matches the total buffer allowance of the plain reader.
const LIMIT: usize = 4usize.saturating_mul(1024 * 1024 * 1024);
const MAX_VIEWS: usize = 262_144;
const MAX_ACCESSORS: usize = 262_144;
const MAX_PRIMITIVES: usize = 262_144;
const MAX_BUFFERS: usize = 16_384;
const MAX_MESHES: usize = 65_536;
const MAX_TEXTURES_EXPAND: usize = 65_536;
const MAX_ACCESSOR_COUNT: usize = 300_000_000;

fn uint(v: &Value, key: &str, default: Option<usize>) -> Result<usize> {
    match v.get(key) {
        None => default.with_context(|| format!("missing {key}")),
        Some(n) => n
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .with_context(|| format!("{key} must be a non-negative integer")),
    }
}
fn word(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize)
}
/// JSON text and the optional binary chunk of a GLB, or the whole file as JSON.
fn split(bytes: &[u8]) -> Result<(&[u8], Option<&[u8]>)> {
    if !bytes.starts_with(b"glTF") {
        return Ok((bytes, None));
    }
    let fault = "truncated or invalid GLB container";
    ensure!(word(bytes, 4) == Some(2), "unsupported GLB version");
    let total = word(bytes, 8).filter(|&n| n <= bytes.len()).context(fault)?;
    let size = word(bytes, 12).context(fault)?;
    ensure!(word(bytes, 16) == Some(0x4E4F_534A), "{fault}");
    let end = 20usize.checked_add(size).filter(|&n| n <= total).context(fault)?;
    let json = &bytes[20..end];
    let Some(size) = word(bytes, end).filter(|_| end + 8 <= total) else {
        return Ok((json, None));
    };
    ensure!(word(bytes, end + 4) == Some(0x004E_4942), "{fault}");
    let stop = (end + 8).checked_add(size).filter(|&n| n <= total).context(fault)?;
    Ok((json, Some(&bytes[end + 8..stop])))
}
fn glb(doc: &Value, mut data: Vec<u8>) -> Result<Vec<u8>> {
    let mut json = serde_json::to_vec(doc)?;
    while json.len() % 4 != 0 {
        json.push(b' ');
    }
    while data.len() % 4 != 0 {
        data.push(0);
    }
    let size = u32::try_from(28 + json.len() + data.len()).context("expanded glTF is too large")?;
    let mut out = Vec::with_capacity(size as usize);
    out.extend_from_slice(b"glTF");
    out.extend(2u32.to_le_bytes());
    out.extend(size.to_le_bytes());
    out.extend((json.len() as u32).to_le_bytes());
    out.extend(b"JSON");
    out.extend(json);
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(b"BIN\0");
    out.extend(data);
    Ok(out)
}

/// All geometry in one growing buffer. Views are rewritten to index it.
struct Expanded {
    data: Vec<u8>,
    views: Vec<Value>,
}
impl Expanded {
    fn append(&mut self, bytes: &[u8]) -> Result<usize> {
        while self.data.len() % 4 != 0 {
            self.data.push(0);
        }
        ensure!(
            bytes.len() <= LIMIT.saturating_sub(self.data.len()),
            "expanded glTF geometry exceeds 4 GiB"
        );
        ensure!(self.views.len() < MAX_VIEWS, "too many glTF buffer views");
        let offset = self.data.len();
        self.data.extend_from_slice(bytes);
        self.views
            .push(json!({"buffer":0,"byteOffset":offset,"byteLength":bytes.len()}));
        Ok(self.views.len() - 1)
    }
    fn room(&self) -> usize {
        LIMIT.saturating_sub(self.data.len())
    }
    /// The bytes of a rewritten view.
    fn view(&self, index: usize) -> Result<(&[u8], Option<usize>)> {
        let view = self.views.get(index).context("missing glTF buffer view")?;
        let offset = uint(view, "byteOffset", Some(0))?;
        let length = uint(view, "byteLength", None)?;
        let bytes = offset
            .checked_add(length)
            .and_then(|end| self.data.get(offset..end))
            .context("glTF buffer view is out of range")?;
        let stride = view.get("byteStride").map(|_| uint(view, "byteStride", None)).transpose()?;
        Ok((bytes, stride))
    }
}

fn meshopt_decode(ext: &Value, source: &[u8], length: usize, room: usize) -> Result<Vec<u8>> {
    use meshopt::ffi;
    let stride = uint(ext, "byteStride", None)?;
    let count = uint(ext, "count", None)?;
    let mode = ext.opt("mode").unwrap_or("ATTRIBUTES");
    let filter = ext.opt("filter").unwrap_or("NONE");
    let size = count
        .checked_mul(stride)
        .filter(|&n| n <= room)
        .context("decoded meshopt view exceeds the geometry budget")?;
    ensure!(
        size == length,
        "meshopt count and byteStride disagree with the view length"
    );
    let valid = match mode {
        "ATTRIBUTES" => (4..=256).contains(&stride) && stride % 4 == 0,
        "TRIANGLES" => matches!(stride, 2 | 4) && count % 3 == 0,
        "INDICES" => matches!(stride, 2 | 4),
        _ => bail!("unknown meshopt mode {mode}"),
    };
    ensure!(valid, "invalid meshopt {mode} stride or count");
    ensure!(
        match filter {
            "NONE" => true,
            "OCTAHEDRAL" => mode == "ATTRIBUTES" && matches!(stride, 4 | 8),
            "QUATERNION" => mode == "ATTRIBUTES" && stride == 8,
            "EXPONENTIAL" => mode == "ATTRIBUTES",
            _ => bail!("unknown meshopt filter {filter}"),
        },
        "meshopt filter {filter} does not fit a {mode} view of stride {stride}"
    );
    let mut out = vec![0u8; size];
    if count == 0 {
        return Ok(out);
    }
    // SAFETY: `out` holds exactly count * stride bytes, the size every
    // decoder writes for the stride and count validated above, and `source`
    // is a live slice. The decoders bound their own reads of untrusted input.
    let code = unsafe {
        let (dst, src, len) = (out.as_mut_ptr().cast(), source.as_ptr(), source.len());
        match mode {
            "ATTRIBUTES" => ffi::meshopt_decodeVertexBuffer(dst, count, stride, src, len),
            "TRIANGLES" => ffi::meshopt_decodeIndexBuffer(dst, count, stride, src, len),
            _ => ffi::meshopt_decodeIndexSequence(dst, count, stride, src, len),
        }
    };
    ensure!(code == 0, "corrupt meshopt {mode} stream (code {code})");
    // SAFETY: the filters rewrite count * stride bytes in place, with the
    // strides they require checked above.
    unsafe {
        let dst = out.as_mut_ptr().cast();
        match filter {
            "OCTAHEDRAL" => ffi::meshopt_decodeFilterOct(dst, count, stride),
            "QUATERNION" => ffi::meshopt_decodeFilterQuat(dst, count, stride),
            "EXPONENTIAL" => ffi::meshopt_decodeFilterExp(dst, count, stride),
            _ => {}
        }
    }
    Ok(out)
}

fn components(kind: &str) -> Result<usize> {
    Ok(match kind {
        "SCALAR" => 1,
        "VEC2" => 2,
        "VEC3" => 3,
        "VEC4" => 4,
        _ => bail!("unsupported accessor type {}", kind.chars().take(16).collect::<String>()),
    })
}
fn accessor<'a>(accessors: &'a mut [Value], v: &Value, what: &str) -> Result<&'a mut Value> {
    let index = v
        .as_u64()
        .with_context(|| format!("{what} must name an accessor"))?;
    accessors
        .get_mut(index as usize)
        .filter(|a| a.is_object())
        .with_context(|| format!("{what} names a missing accessor"))
}

/// Decode one primitive's Draco stream and point its accessors at the result.
/// A decoder may split or merge points, so every count comes from the stream.
fn draco_primitive(
    primitive: &mut Value,
    ext: &Value,
    accessors: &mut Vec<Value>,
    out: &mut Expanded,
) -> Result<()> {
    ensure!(
        uint(primitive, "mode", Some(4))? == 4,
        "Draco primitives must use triangle list mode"
    );
    let limits = DecodeLimits::default()
        .with_max_points(MAX_VERTICES as u64)
        .with_max_faces(MAX_TRIANGLES as u64)
        .with_max_decoded_bytes(out.room() as u64);
    let mut mesh = DracoMesh::new();
    {
        let (bytes, stride) = out.view(uint(ext, "bufferView", None)?)?;
        ensure!(stride.is_none(), "a Draco buffer view cannot have a stride");
        let mut buffer = DecoderBuffer::new(bytes).with_limits(limits);
        MeshDecoder::new()
            .decode(&mut buffer, &mut mesh)
            .map_err(|e| anyhow::anyhow!("Draco stream rejected: {e}"))?;
    }
    let points = mesh.num_points();
    let faces = mesh.num_faces();
    ensure!(
        points > 0 && faces > 0 && points <= MAX_VERTICES && faces <= MAX_TRIANGLES,
        "Draco stream holds no triangles or exceeds the import budget"
    );
    let mut indices = Vec::with_capacity(faces * 12);
    for face in 0..faces {
        for point in mesh.face(FaceIndex(face as u32)) {
            ensure!((point.0 as usize) < points, "Draco face index out of range");
            indices.extend(point.0.to_le_bytes());
        }
    }
    let links = ext["attributes"]
        .as_object()
        .context("Draco extension lacks attributes")?;
    ensure!(links.len() <= 64, "too many Draco attributes");
    for (semantic, id) in links {
        let id = id
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .context("invalid Draco attribute id")?;
        let attribute = mesh
            .attribute_by_unique_id(id)
            .with_context(|| format!("Draco stream has no attribute {id} for {semantic}"))?;
        let component = match attribute.data_type() {
            DataType::Int8 => 5120,
            DataType::Uint8 => 5121,
            DataType::Int16 => 5122,
            DataType::Uint16 => 5123,
            DataType::Uint32 => 5125,
            DataType::Float32 => 5126,
            other => bail!("Draco attribute {semantic} has unsupported type {other:?}"),
        };
        let data = attribute
            .read_packed_bytes(points)
            .map_err(|e| anyhow::anyhow!("Draco attribute {semantic} unreadable: {e}"))?;
        let target = accessor(
            accessors,
            &primitive["attributes"][semantic],
            "a Draco attribute",
        )?;
        let width = components(target.opt("type").unwrap_or(""))?;
        ensure!(
            attribute.num_components() as usize == width
                && data.len() == points * width * attribute.data_type().byte_length(),
            "Draco attribute {semantic} does not match its accessor type"
        );
        let view = out.append(&data)?;
        let fields = target.as_object_mut().context("invalid accessor")?;
        fields.remove("byteOffset");
        fields.remove("sparse");
        if component == 5126 {
            fields.remove("normalized");
        }
        fields.insert("bufferView".into(), json!(view));
        fields.insert("componentType".into(), json!(component));
        fields.insert("count".into(), json!(points));
    }
    let view = out.append(&indices)?;
    let list = json!({"bufferView":view,"componentType":5125,"count":faces * 3,"type":"SCALAR"});
    if primitive.get("indices").is_some() {
        *accessor(accessors, &primitive["indices"], "primitive indices")? = list;
    } else {
        ensure!(accessors.len() < MAX_ACCESSORS, "too many glTF accessors");
        primitive["indices"] = json!(accessors.len());
        accessors.push(list);
    }
    Ok(())
}

/// Convert one integer geometry accessor to floats, applying `normalized`.
fn dequantize(target: &mut Value, out: &mut Expanded) -> Result<()> {
    let component = uint(target, "componentType", None)?;
    let (size, signed) = match component {
        5120 => (1, true),
        5121 => (1, false),
        5122 => (2, true),
        5123 => (2, false),
        5125 => (4, false),
        _ => bail!("unsupported quantized component type {component}"),
    };
    ensure!(
        target.get("sparse").is_none(),
        "sparse quantized accessors are not supported"
    );
    let width = components(target.opt("type").unwrap_or(""))?;
    let count = uint(target, "count", None)?;
    ensure!((1..=MAX_ACCESSOR_COUNT).contains(&count), "invalid accessor count");
    let normalized = target["normalized"].as_bool().unwrap_or(false);
    let (bytes, stride) = out.view(uint(target, "bufferView", None)?)?;
    let element = width * size;
    let stride = stride.unwrap_or(element);
    let start = uint(target, "byteOffset", Some(0))?;
    ensure!(
        (element..=252).contains(&stride)
            && (count - 1)
                .checked_mul(stride)
                .and_then(|n| n.checked_add(start))
                .and_then(|n| n.checked_add(element))
                .is_some_and(|n| n <= bytes.len()),
        "invalid glTF accessor stride or range"
    );
    let scale = match (normalized, size, signed) {
        (false, ..) => 1.,
        (true, 1, true) => 127.,
        (true, 1, false) => 255.,
        (true, 2, true) => 32767.,
        (true, 2, false) => 65535.,
        _ => bail!("normalized 32-bit accessors are not supported"),
    };
    let float_bytes = count
        .checked_mul(width)
        .and_then(|n| n.checked_mul(4))
        .filter(|&n| n <= out.room())
        .context("expanded glTF geometry exceeds 4 GiB")?;
    let mut floats = Vec::with_capacity(float_bytes);
    let mut low = vec![f32::MAX; width];
    let mut high = vec![f32::MIN; width];
    for i in 0..count {
        let at = start + i * stride;
        for c in 0..width {
            let raw = &bytes[at + c * size..at + (c + 1) * size];
            let value = match (size, signed) {
                (1, true) => raw[0] as i8 as f32,
                (1, false) => raw[0] as f32,
                (2, true) => i16::from_le_bytes([raw[0], raw[1]]) as f32,
                (2, false) => u16::from_le_bytes([raw[0], raw[1]]) as f32,
                _ => u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]) as f32,
            };
            let value = (value / scale).max(if normalized { -1. } else { f32::MIN });
            low[c] = low[c].min(value);
            high[c] = high[c].max(value);
            floats.extend(value.to_le_bytes());
        }
    }
    let view = out.append(&floats)?;
    let fields = target.as_object_mut().context("invalid accessor")?;
    fields.remove("byteOffset");
    fields.remove("normalized");
    fields.insert("bufferView".into(), json!(view));
    fields.insert("componentType".into(), json!(5126));
    if fields.contains_key("min") || fields.contains_key("max") {
        fields.insert("min".into(), json!(low));
        fields.insert("max".into(), json!(high));
    }
    Ok(())
}

/// What `guard` reads of a document. Everything else is skipped unread.
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct Outline {
    accessors: Vec<serde::de::IgnoredAny>,
    nodes: Vec<serde::de::IgnoredAny>,
    meshes: Vec<OutlineMesh>,
    animations: Vec<OutlineAnimation>,
}
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct OutlineMesh {
    primitives: Vec<OutlinePrimitive>,
}
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct OutlinePrimitive {
    attributes: serde_json::Map<String, Value>,
}
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct OutlineAnimation {
    channels: Vec<OutlineChannel>,
}
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct OutlineChannel {
    target: serde_json::Map<String, Value>,
}
/// The validating reader indexes a primitive's POSITION accessor before it
/// reports that index as out of range, and never validates animation channel
/// targets, which the document accessors later unwrap. A damaged file would
/// panic in either place, so both are checked here first.
pub(in crate::model) fn guard(bytes: &[u8]) -> Result<()> {
    let (text, _) = split(bytes)?;
    let Ok(doc) = serde_json::from_slice::<Outline>(text) else {
        // The reader reports a malformed document itself.
        return Ok(());
    };
    for (m, mesh) in doc.meshes.iter().enumerate() {
        for (p, primitive) in mesh.primitives.iter().enumerate() {
            if let Some(index) = primitive.attributes.get("POSITION").and_then(Value::as_u64) {
                ensure!(
                    index < doc.accessors.len() as u64,
                    "mesh {m} primitive {p} names POSITION accessor {index}, which is missing"
                );
            }
        }
    }
    for (a, animation) in doc.animations.iter().enumerate() {
        for (c, channel) in animation.channels.iter().enumerate() {
            if let Some(node) = channel.target.get("node").and_then(Value::as_u64) {
                ensure!(
                    node < doc.nodes.len() as u64,
                    "animation {a} channel {c} targets node {node}, which is missing"
                );
            }
            if let Some(path) = channel.target.get("path").and_then(Value::as_str) {
                ensure!(
                    matches!(path, "translation" | "rotation" | "scale" | "weights"),
                    "animation {a} channel {c} targets the unknown path {}",
                    path.chars().take(32).collect::<String>()
                );
            }
        }
    }
    Ok(())
}

/// A cheap scan of the JSON text. A hit still needs `extensionsUsed` to agree.
fn mentioned(text: &[u8]) -> bool {
    let mentions = |name: &str| text.windows(name.len()).any(|w| w == name.as_bytes());
    NAMES.into_iter().any(mentions)
}
/// Whether a GLB or glTF needs this pass. Such a file always takes the model
/// conversion path, because the legacy inline mesh reader cannot decode it.
pub(in crate::model) fn required(bytes: &[u8]) -> bool {
    split(bytes).is_ok_and(|(text, _)| mentioned(text))
}

/// `None` when the document needs no rewriting.
pub(super) fn expand(files: &Files, file: &str) -> Result<Option<Vec<u8>>> {
    let (text, binary) = split(&files[file])?;
    if !mentioned(text) {
        return Ok(None);
    }
    let mut doc: Value = serde_json::from_slice(text).context("invalid glTF JSON")?;
    let used = |doc: &Value, name: &str| {
        ["extensionsUsed", "extensionsRequired"].iter().any(|key| {
            doc[*key]
                .as_array()
                .is_some_and(|list| list.iter().any(|v| v == name))
        })
    };
    if !NAMES.into_iter().any(|name| used(&doc, name)) {
        return Ok(None);
    }
    ensure!(doc.is_object(), "invalid glTF document");
    let take = |doc: &mut Value, key: &str, limit: usize| -> Result<Vec<Value>> {
        match doc.get_mut(key).map(Value::take) {
            None | Some(Value::Null) => Ok(vec![]),
            Some(Value::Array(list)) if list.len() <= limit => Ok(list),
            _ => bail!("glTF {key} is not an array within the import budget"),
        }
    };
    let buffers = take(&mut doc, "buffers", MAX_BUFFERS)?;
    let views = take(&mut doc, "bufferViews", MAX_VIEWS)?;
    let mut accessors = take(&mut doc, "accessors", MAX_ACCESSORS)?;
    let mut out = Expanded {
        data: vec![],
        views: Vec::with_capacity(views.len()),
    };
    // Concatenate real buffers. A meshopt fallback buffer has no bytes.
    let mut bases = Vec::with_capacity(buffers.len());
    let mut binary = binary;
    for (i, buffer) in buffers.iter().enumerate() {
        let length = uint(buffer, "byteLength", None)?;
        let loaded = if let Some(uri) = buffer.opt("uri") {
            Some(external(files, file, uri)?)
        } else if i == 0 && binary.is_some() {
            binary.take().map(<[u8]>::to_vec)
        } else {
            ensure!(
                buffer["extensions"][MESHOPT]["fallback"] == true,
                "glTF buffer {i} has no data"
            );
            None
        };
        bases.push(match loaded {
            Some(bytes) => {
                ensure!(bytes.len() >= length, "invalid glTF buffer length");
                while out.data.len() % 4 != 0 {
                    out.data.push(0);
                }
                ensure!(length <= out.room(), "glTF buffers exceed 4 GiB");
                out.data.extend_from_slice(&bytes[..length]);
                Some((out.data.len() - length, length))
            }
            None => None,
        });
    }
    let range = |bases: &[Option<(usize, usize)>], v: &Value| -> Result<(usize, usize)> {
        let (base, size) = bases
            .get(uint(v, "buffer", None)?)
            .copied()
            .context("missing glTF buffer")?
            .context("buffer view points into a fallback buffer without compressed data")?;
        let offset = uint(v, "byteOffset", Some(0))?;
        let length = uint(v, "byteLength", None)?;
        ensure!(
            offset.checked_add(length).is_some_and(|end| end <= size),
            "invalid glTF buffer view"
        );
        Ok((base + offset, length))
    };
    // Plain views first, so their offsets never move behind decoded data.
    let mut pending = vec![];
    for (i, mut view) in views.into_iter().enumerate() {
        ensure!(view.is_object(), "invalid glTF buffer view");
        let ext = view
            .get_mut("extensions")
            .and_then(|e| e.as_object_mut())
            .and_then(|e| e.remove(MESHOPT));
        if view["extensions"].as_object().is_some_and(|e| e.is_empty()) {
            view.as_object_mut().unwrap().remove("extensions");
        }
        if let Some(ext) = ext {
            pending.push((i, ext));
        } else {
            let (offset, _) = range(&bases, &view)?;
            view["buffer"] = json!(0);
            view["byteOffset"] = json!(offset);
        }
        out.views.push(view);
    }
    for (i, ext) in pending {
        let (offset, length) = range(&bases, &ext)?;
        let declared = uint(&out.views[i], "byteLength", None)?;
        let source = &out.data[offset..offset + length];
        let decoded = meshopt_decode(&ext, source, declared, out.room())
            .with_context(|| format!("bufferView {i}"))?;
        while out.data.len() % 4 != 0 {
            out.data.push(0);
        }
        out.views[i]["buffer"] = json!(0);
        out.views[i]["byteOffset"] = json!(out.data.len());
        out.data.extend_from_slice(&decoded);
    }
    let mut meshes = take(&mut doc, "meshes", MAX_MESHES)?;
    let mut total = 0usize;
    let mut decoded = BTreeSet::new();
    let mut geometry = BTreeSet::new();
    for (m, mesh) in meshes.iter_mut().enumerate() {
        let Some(primitives) = mesh.get_mut("primitives").and_then(Value::as_array_mut) else {
            continue;
        };
        total += primitives.len();
        ensure!(total <= MAX_PRIMITIVES, "too many glTF primitives");
        for (p, primitive) in primitives.iter_mut().enumerate() {
            ensure!(primitive.is_object(), "invalid glTF primitive");
            let ext = primitive
                .get_mut("extensions")
                .and_then(|e| e.as_object_mut())
                .and_then(|e| e.remove(DRACO));
            if primitive["extensions"].as_object().is_some_and(|e| e.is_empty()) {
                primitive.as_object_mut().unwrap().remove("extensions");
            }
            if let Some(ext) = ext {
                // Instanced primitives share accessors. Decode each stream once.
                let key = serde_json::to_string(&(
                    &ext,
                    &primitive["attributes"],
                    &primitive["indices"],
                ))?;
                if primitive.get("indices").is_none() || decoded.insert(key) {
                    draco_primitive(primitive, &ext, &mut accessors, &mut out)
                        .with_context(|| format!("mesh {m} primitive {p}"))?;
                }
            }
            let sets = std::iter::once(&primitive["attributes"])
                .chain(primitive["targets"].as_array().into_iter().flatten());
            for set in sets {
                for (semantic, index) in set.as_object().into_iter().flatten() {
                    let texture = semantic.starts_with("TEXCOORD_");
                    if texture || matches!(semantic.as_str(), "POSITION" | "NORMAL" | "TANGENT") {
                        if let Some(index) = index.as_u64() {
                            geometry.insert((index as usize, texture));
                        }
                    }
                }
            }
        }
    }
    for (index, texture) in geometry {
        let Some(target) = accessors.get_mut(index).filter(|a| a.is_object()) else {
            continue;
        };
        let component = target["componentType"].as_u64().unwrap_or(0);
        // Unsigned normalized coordinates are core glTF and read directly.
        let core = texture
            && matches!(component, 5121 | 5123)
            && target["normalized"].as_bool().unwrap_or(false);
        if component != 5126 && !core {
            dequantize(target, &mut out).with_context(|| format!("accessor {index}"))?;
        }
    }
    // A texture that offers a KTX2 image uses it. The texture decoder reads
    // the container, so only the image reference has to move.
    if let Some(textures) = doc.get_mut("textures").and_then(Value::as_array_mut) {
        ensure!(textures.len() <= MAX_TEXTURES_EXPAND, "too many glTF textures");
        for (i, texture) in textures.iter_mut().enumerate() {
            let Some(ext) = texture
                .get_mut("extensions")
                .and_then(|e| e.as_object_mut())
                .and_then(|e| e.remove(BASISU))
            else {
                continue;
            };
            let source = uint(&ext, "source", None)
                .with_context(|| format!("texture {i} {BASISU}"))?;
            if texture["extensions"].as_object().is_some_and(|e| e.is_empty()) {
                texture.as_object_mut().unwrap().remove("extensions");
            }
            texture["source"] = json!(source);
        }
    }
    for key in ["extensionsUsed", "extensionsRequired"] {
        let Some(list) = doc.get_mut(key).and_then(Value::as_array_mut) else {
            continue;
        };
        list.retain(|v| !NAMES.iter().any(|name| v == name));
        if list.is_empty() {
            doc.as_object_mut().unwrap().remove(key);
        }
    }
    let fields = doc.as_object_mut().context("invalid glTF document")?;
    if !meshes.is_empty() {
        fields.insert("meshes".into(), Value::Array(meshes));
    }
    if !accessors.is_empty() {
        fields.insert("accessors".into(), Value::Array(accessors));
    }
    if !out.views.is_empty() {
        fields.insert("bufferViews".into(), Value::Array(out.views));
    }
    if !out.data.is_empty() {
        fields.insert("buffers".into(), json!([{"byteLength":out.data.len()}]));
    }
    Ok(Some(glb(&doc, out.data)?))
}
