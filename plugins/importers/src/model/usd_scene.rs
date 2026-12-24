//! Universal Scene Description stages: `.usda` text, `.usdc` crates, either
//! of them as `.usd`, and `.usdz` packages. The `openusd` crate parses the
//! layers and composes them (sublayers, references, payloads, inherits,
//! variants and instances) from the bounded in-memory archive only. This
//! module reads the composed stage: transforms, polygon meshes, preview
//! surface materials, skeletons and skeletal animation.
//!
//! Every binary layer is checked first, so no table or array the reader
//! decodes can be larger than the budgets below. Text layers cannot expand.
use super::*;
use glam::{DMat4, DQuat, DVec3};
use image::Rgba;
use openusd::{ar, sdf, usd, vt};
use std::collections::HashMap;
use std::sync::Arc;

pub(super) const EXTENSIONS: [&str; 3] = [".usd", ".usda", ".usdc"];
const MAX_LAYERS: usize = 1024;
/// Layers in one composed layer stack, its sublayers counted per path.
const MAX_STACK: usize = 4096;
const MAX_LAYER_BYTES: usize = 2usize.saturating_mul(1024 * 1024 * 1024);
const MAX_TEXT: usize = 512 << 20;
/// Tokens, strings, fields, paths and specs of one crate.
const MAX_TABLE: u64 = 1 << 20;
/// Decoded bytes of one array, or of every sample of one animated attribute.
const MAX_ARRAY: u64 = 2u64 << 30;
const MAX_VISITS: usize = 8 << 20;
const MAX_NESTING: usize = 32;
const MAX_PRIMS: usize = 1_048_576;
const MAX_DEPTH: usize = 256;
const MAX_POINTS: usize = 200_000_000;
const MAX_CORNERS: usize = 4096;
const MAX_MATERIALS: usize = 16_384;
const MAX_SUBSETS: usize = 16_384;
const MAX_LINKS: usize = 8;
const MAX_OPS: usize = 64;
const MAX_INFLUENCES: usize = 64;
const NONE: u32 = u32::MAX;
/// The text parser recurses once per nested prim, variant or dictionary, up
/// to its own limit of 256. This stack holds that on any calling thread.
const STACK: usize = 32 << 20;

/// One line, without the source excerpt a parse error carries.
fn fail(error: impl std::fmt::Display) -> anyhow::Error {
    let text = error.to_string();
    let line = text.lines().next().unwrap_or("").trim();
    anyhow::anyhow!("USD: {}", line.chars().take(240).collect::<String>())
}
fn short(text: &str) -> String {
    let mut out = text.chars().take(96).collect::<String>();
    if out.len() < text.len() {
        out.push('…');
    }
    out
}

/// The sizes a crate declares, read straight from its bytes.
struct Budget<'a> {
    bytes: &'a [u8],
    /// Before 0.7 an array count is 32 bits. Before 0.5 a shape precedes it.
    narrow: bool,
    shaped: bool,
    visits: usize,
}
impl Budget<'_> {
    fn slice(&self, at: u64, size: usize) -> Result<&[u8]> {
        usize::try_from(at)
            .ok()
            .and_then(|at| self.bytes.get(at..at.checked_add(size)?))
            .context("a USD crate offset lies outside the file")
    }
    fn word(&self, at: u64) -> Result<u64> {
        Ok(u64::from_le_bytes(self.slice(at, 8)?.try_into().unwrap()))
    }
    /// A stored offset is relative to its own position.
    fn jump(&self, at: u64) -> Result<u64> {
        at.checked_add_signed(self.word(at)? as i64)
            .filter(|&target| target < self.bytes.len() as u64)
            .context("a USD crate offset lies outside the file")
    }
    /// Decoded bytes of the arrays one value representation leads to.
    fn rep(&mut self, rep: u64, depth: usize) -> Result<u64> {
        self.visits += 1;
        ensure!(
            depth <= MAX_NESTING && self.visits <= MAX_VISITS,
            "a USD crate nests or repeats values beyond the import budget"
        );
        let (kind, payload) = ((rep >> 48) & 0xff, rep & ((1 << 48) - 1));
        if rep & (1 << 62) != 0 || payload == 0 {
            return Ok(0);
        }
        if rep & (1 << 63) != 0 {
            let at = payload + if self.shaped { 4 } else { 0 };
            let count = if self.narrow {
                u32::from_le_bytes(self.slice(at, 4)?.try_into().unwrap()) as u64
            } else {
                self.word(at)?
            };
            let size = match kind {
                1 | 2 => 1,
                7 => 2,
                3 | 4 | 8 | 21 => 4,
                25 => 6,
                5 | 6 | 9 | 18 | 20 | 22 | 29 | 56 => 8,
                24 | 26 => 12,
                17 | 19 | 28 | 30 => 16,
                23 => 24,
                10 | 11 | 12 | 13 | 16 | 27 | 57 => 32,
                14 => 72,
                _ => 128,
            };
            return count
                .checked_mul(size)
                .filter(|&total| total <= MAX_ARRAY)
                .with_context(|| {
                    format!("a USD array of {count} elements exceeds the 2 GiB import budget")
                });
        }
        let mut total = 0u64;
        let mut add = |bytes: u64| -> Result<()> {
            total = total.saturating_add(bytes);
            ensure!(
                total <= MAX_ARRAY,
                "one USD attribute holds more than 2 GiB of samples"
            );
            Ok(())
        };
        match kind {
            // Time samples: the times, then one value per time.
            46 => {
                let at = self.jump(payload)?;
                add(self.rep(self.word(at)?, depth + 1)?)?;
                let at = self.jump(at + 8)?;
                let count = self.word(at)?;
                ensure!(
                    count <= NATIVE_MAX_KEYS as u64,
                    "one USD attribute has more than {NATIVE_MAX_KEYS} time samples"
                );
                for i in 0..count {
                    add(self.rep(self.word(at + 8 + i * 8)?, depth + 1)?)?;
                }
            }
            // Dictionary: a string index, then an offset to each value.
            31 => {
                let count = self.word(payload)?;
                ensure!(count <= 65_536, "a USD dictionary has more than 65536 entries");
                let mut at = payload + 8;
                for _ in 0..count {
                    let target = self.jump(at + 4)?;
                    add(self.rep(self.word(target)?, depth + 1)?)?;
                    at = target + 8;
                }
            }
            _ => {}
        }
        Ok(total)
    }
}

/// Rejects a crate whose tables or arrays would decode past the budgets,
/// before the reader allocates anything for them.
fn crate_budget(bytes: &[u8]) -> Result<()> {
    ensure!(bytes.len() >= 88, "the USD crate is truncated");
    let (major, minor, patch) = (bytes[8], bytes[9], bytes[10]);
    ensure!(
        major == 0 && (4..=12).contains(&minor),
        "USD crate version {major}.{minor}.{patch} is not supported. Versions 0.4 to 0.12 are read"
    );
    let mut budget = Budget {
        bytes,
        narrow: minor < 7,
        shaped: minor < 5,
        visits: 0,
    };
    let toc = budget.word(16)?;
    let sections = budget.word(toc)?;
    ensure!(
        (1..=64).contains(&sections),
        "the USD crate section table is malformed"
    );
    for i in 0..sections {
        let at = toc + 8 + i * 32;
        let label = budget.slice(at, 16)?;
        let label = &label[..label.iter().position(|&b| b == 0).unwrap_or(16)];
        let (start, size) = (budget.word(at + 16)?, budget.word(at + 24)?);
        ensure!(
            start
                .checked_add(size)
                .is_some_and(|end| end <= bytes.len() as u64),
            "a USD crate section lies outside the file"
        );
        let limit = match label {
            b"TOKENS" | b"STRINGS" | b"FIELDS" | b"PATHS" | b"SPECS" => MAX_TABLE,
            b"FIELDSETS" => MAX_TABLE * 8,
            _ => continue,
        };
        if size < 8 {
            continue;
        }
        let count = budget.word(start)?;
        let second = if matches!(label, b"TOKENS" | b"PATHS") && size >= 16 {
            budget.word(start + 8)?
        } else {
            0
        };
        ensure!(
            count <= limit && second <= if label == b"TOKENS" { MAX_TEXT as u64 } else { limit },
            "a USD crate table of {} entries exceeds the import budget of {limit}",
            count.max(second)
        );
    }
    let file = openusd::usdc::CrateFile::open(bytes.to_vec()).map_err(fail)?;
    file.validate().map_err(fail)?;
    for field in &file.fields {
        budget.rep(field.value_rep.0, 0)?;
    }
    Ok(())
}

/// The first member of a USDZ package is its default layer.
pub(super) fn default_layer(bytes: &[u8]) -> Option<String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).ok()?;
    let name = zip.by_index(0).ok()?.name().to_string();
    let lower = name.to_lowercase();
    EXTENSIONS.iter().any(|e| lower.ends_with(e)).then_some(name)
}

fn normal(path: &str) -> String {
    let mut parts = Vec::new();
    for part in path.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    format!("/{}", parts.join("/"))
}

/// An asset path as an archive member name, relative to the layer naming it.
fn identify(asset_path: &str, anchor: &str) -> String {
    if asset_path.is_empty() || asset_path.len() > 2048 {
        return String::new();
    }
    if asset_path.starts_with(['/', '\\']) {
        return normal(asset_path);
    }
    let folder = anchor.rsplit_once('/').map_or("", |(folder, _)| folder);
    normal(&format!("{folder}/{asset_path}"))
}

/// The composer expands a sublayer once per path that reaches it, skipping
/// only a layer already above it, so shared sublayers multiply. Walk every
/// layer stack the archive can form with the same rule and refuse one that
/// would hold more than MAX_STACK layers, before the composer expands it.
/// A sublayer given as an expression may name any layer.
fn sublayer_stacks(layers: &BTreeMap<String, Vec<u8>>) -> Result<()> {
    if layers.len() < 2 {
        return Ok(());
    }
    let mut edges = BTreeMap::new();
    for (name, bytes) in layers {
        // A layer that does not parse is reported by the composer if used.
        let listed = sdf::Layer::from_bytes(short(name), bytes.clone())
            .ok()
            .and_then(|layer| layer.pseudo_root().and_then(|root| root.sublayers()))
            .unwrap_or_default();
        ensure!(
            listed.len() <= MAX_LAYERS,
            "USD layer {} lists more than {MAX_LAYERS} sublayers",
            short(name)
        );
        let mut children = Vec::new();
        for path in &listed {
            if path.starts_with('`') {
                children.extend(layers.keys().cloned());
            } else {
                children.push(identify(path, name));
            }
        }
        children.retain(|child| layers.contains_key(child));
        edges.insert(name.clone(), children);
    }
    for root in layers.keys() {
        let mut members = 0;
        let mut above = BTreeSet::new();
        let mut work = vec![(root, false)];
        while let Some((layer, leaving)) = work.pop() {
            if leaving {
                above.remove(layer);
                continue;
            }
            members += 1;
            ensure!(
                members <= MAX_STACK,
                "the sublayers of {} expand to more than {MAX_STACK} layers. Share fewer sublayers between layers",
                short(root)
            );
            above.insert(layer);
            work.push((layer, true));
            for child in edges[layer].iter().rev() {
                if !above.contains(child) {
                    work.push((child, false));
                }
            }
        }
    }
    Ok(())
}

/// Serves layers from the archive alone. A path that is not a member is
/// unresolved; the host filesystem and the network are never consulted.
struct Archive {
    layers: Arc<BTreeMap<String, Vec<u8>>>,
    names: Arc<BTreeSet<String>>,
}
impl ar::Resolver for Archive {
    fn create_identifier(&self, asset_path: &str, anchor: Option<&ar::ResolvedPath>) -> String {
        let base = anchor
            .map(|a| a.to_string_lossy().into_owned())
            .unwrap_or_default();
        identify(asset_path, &base)
    }
    fn resolve(&self, asset_path: &str) -> Option<ar::ResolvedPath> {
        self.names
            .contains(asset_path)
            .then(|| ar::ResolvedPath::new(asset_path))
    }
    fn resolve_for_new_asset(&self, _: &str) -> Option<ar::ResolvedPath> {
        None
    }
    fn open_asset(&self, resolved: &ar::ResolvedPath) -> std::io::Result<Box<dyn ar::Asset>> {
        let bytes = self
            .layers
            .get(&*resolved.to_string_lossy())
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "not a USD layer"))?;
        Ok(Box::new(std::io::Cursor::new(bytes.clone())))
    }
}

fn open(files: &Files, file: &str) -> Result<usd::Stage> {
    let mut layers = BTreeMap::new();
    let mut total: usize = 0;
    for (name, bytes) in files {
        let lower = name.to_lowercase();
        if !EXTENSIONS.iter().any(|e| lower.ends_with(e)) || name.contains("__MACOSX") {
            continue;
        }
        total = total.saturating_add(bytes.len());
        ensure!(
            layers.len() < MAX_LAYERS && total <= MAX_LAYER_BYTES,
            "the archive holds more than {MAX_LAYERS} USD layers or 2 GiB of them"
        );
        if bytes.starts_with(openusd::usdc::MAGIC) {
            crate_budget(bytes).with_context(|| format!("USD layer {}", short(name)))?;
        } else {
            ensure!(
                bytes.len() <= MAX_TEXT,
                "USD text layer {} exceeds 512 MiB. Save it as a binary .usdc layer",
                short(name)
            );
        }
        layers.insert(normal(name), bytes.clone());
    }
    let root = normal(file);
    ensure!(layers.contains_key(&root), "{} is not a USD layer", short(file));
    sublayer_stacks(&layers)?;
    let names = files.keys().map(|k| normal(k)).collect();
    usd::Stage::builder()
        .resolver(Archive {
            layers: Arc::new(layers),
            names: Arc::new(names),
        })
        .open(&root)
        .map_err(fail)
}

fn text(value: &vt::Value) -> Option<String> {
    match value {
        vt::Value::Token(t) => Some(t.as_str().to_string()),
        vt::Value::String(s) => Some(s.clone()),
        _ => None,
    }
}
fn tokens(value: &vt::Value) -> Option<Vec<String>> {
    match value {
        vt::Value::TokenVec(v) => Some(v.iter().map(|t| t.as_str().to_string()).collect()),
        vt::Value::StringVec(v) => Some(v.clone()),
        _ => None,
    }
}
fn number(value: &vt::Value) -> Option<f64> {
    Some(match value {
        vt::Value::Float(v) => *v as f64,
        vt::Value::Double(v) => *v,
        vt::Value::Half(v) => v.to_f64(),
        vt::Value::Int(v) => *v as f64,
        vt::Value::Uint(v) => *v as f64,
        vt::Value::Int64(v) => *v as f64,
        vt::Value::Bool(v) => *v as u8 as f64,
        _ => return None,
    })
}
fn ints(value: &vt::Value) -> Option<Vec<i64>> {
    Some(match value {
        vt::Value::IntVec(v) => v.iter().map(|&i| i as i64).collect(),
        vt::Value::UintVec(v) => v.iter().map(|&i| i as i64).collect(),
        vt::Value::Int64Vec(v) => v.clone(),
        vt::Value::UcharVec(v) => v.iter().map(|&i| i as i64).collect(),
        _ => return None,
    })
}
fn floats(value: &vt::Value) -> Option<Vec<f32>> {
    Some(match value {
        vt::Value::FloatVec(v) => v.clone(),
        vt::Value::DoubleVec(v) => v.iter().map(|&x| x as f32).collect(),
        vt::Value::HalfVec(v) => v.iter().map(|x| x.to_f32()).collect(),
        _ => return None,
    })
}
fn pairs(value: &vt::Value) -> Option<Vec<Vec2>> {
    Some(match value {
        vt::Value::Vec2fVec(v) => v.iter().map(|p| Vec2::new(p.x, p.y)).collect(),
        vt::Value::Vec2dVec(v) => v.iter().map(|p| Vec2::new(p.x as f32, p.y as f32)).collect(),
        vt::Value::Vec2hVec(v) => v
            .iter()
            .map(|p| Vec2::new(p.x.to_f32(), p.y.to_f32()))
            .collect(),
        _ => return None,
    })
}
fn triples(value: &vt::Value) -> Option<Vec<Vec3>> {
    Some(match value {
        vt::Value::Vec3fVec(v) => v.iter().map(|p| Vec3::new(p.x, p.y, p.z)).collect(),
        vt::Value::Vec3dVec(v) => v
            .iter()
            .map(|p| Vec3::new(p.x as f32, p.y as f32, p.z as f32))
            .collect(),
        vt::Value::Vec3hVec(v) => v
            .iter()
            .map(|p| Vec3::new(p.x.to_f32(), p.y.to_f32(), p.z.to_f32()))
            .collect(),
        _ => return None,
    })
}
fn pair(value: &vt::Value) -> Option<Vec2> {
    Some(match value {
        vt::Value::Vec2f(p) => Vec2::new(p.x, p.y),
        vt::Value::Vec2d(p) => Vec2::new(p.x as f32, p.y as f32),
        vt::Value::Vec2h(p) => Vec2::new(p.x.to_f32(), p.y.to_f32()),
        _ => return None,
    })
}
fn triple(value: &vt::Value) -> Option<DVec3> {
    Some(match value {
        vt::Value::Vec3f(p) => DVec3::new(p.x as f64, p.y as f64, p.z as f64),
        vt::Value::Vec3d(p) => DVec3::new(p.x, p.y, p.z),
        vt::Value::Vec3h(p) => DVec3::new(p.x.to_f64(), p.y.to_f64(), p.z.to_f64()),
        _ => return None,
    })
}
fn quad(value: &vt::Value) -> Option<[f32; 4]> {
    Some(match value {
        vt::Value::Vec4f(p) => [p.x, p.y, p.z, p.w],
        vt::Value::Vec4d(p) => [p.x as f32, p.y as f32, p.z as f32, p.w as f32],
        _ => return None,
    })
}
fn rotation(value: &vt::Value) -> Option<DQuat> {
    Some(match value {
        vt::Value::Quatf(q) => DQuat::from_xyzw(q.x as f64, q.y as f64, q.z as f64, q.w as f64),
        vt::Value::Quatd(q) => DQuat::from_xyzw(q.x, q.y, q.z, q.w),
        vt::Value::Quath(q) => {
            DQuat::from_xyzw(q.x.to_f64(), q.y.to_f64(), q.z.to_f64(), q.w.to_f64())
        }
        _ => return None,
    })
}
fn rotations(value: &vt::Value) -> Option<Vec<[f32; 4]>> {
    Some(match value {
        vt::Value::QuatfVec(v) => v.iter().map(|q| [q.x, q.y, q.z, q.w]).collect(),
        vt::Value::QuatdVec(v) => v
            .iter()
            .map(|q| [q.x as f32, q.y as f32, q.z as f32, q.w as f32])
            .collect(),
        vt::Value::QuathVec(v) => v
            .iter()
            .map(|q| [q.x.to_f32(), q.y.to_f32(), q.z.to_f32(), q.w.to_f32()])
            .collect(),
        _ => return None,
    })
}
/// USD stores row vectors in row order, which is this column order.
fn matrix(value: &vt::Value) -> Option<DMat4> {
    match value {
        vt::Value::Matrix4d(m) => Some(DMat4::from_cols_array(&m.0)),
        _ => None,
    }
}
fn matrices(value: &vt::Value) -> Option<Vec<Mat4>> {
    match value {
        vt::Value::Matrix4dVec(v) => Some(
            v.iter()
                .map(|m| DMat4::from_cols_array(&m.0).as_mat4())
                .collect(),
        ),
        _ => None,
    }
}

/// A rest transform as translation, rotation and scale, when it is one.
fn decompose(m: Mat4) -> Option<Local> {
    if !m.is_finite() || m.determinant().abs() < 1e-20 {
        return None;
    }
    let (scale, rotation, translation) = m.to_scale_rotation_translation();
    let rotation = rotation.normalize();
    let back = Mat4::from_scale_rotation_translation(scale, rotation, translation);
    let size = m.to_cols_array().iter().fold(1f32, |a, b| a.max(b.abs()));
    (rotation.is_finite() && back.abs_diff_eq(m, 1e-4 * size)).then_some(Local {
        translation: translation.to_array(),
        rotation: rotation.to_array(),
        scale: scale.to_array(),
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Constant,
    Uniform,
    Vertex,
    FaceVarying,
}
struct Primvar<T> {
    values: Vec<T>,
    indices: Option<Vec<i64>>,
    mode: Mode,
}
impl<T: Copy> Primvar<T> {
    fn slot(&self, face: usize, point: usize, corner: usize) -> u32 {
        let element = match self.mode {
            Mode::Constant => 0,
            Mode::Uniform => face,
            Mode::Vertex => point,
            Mode::FaceVarying => corner,
        };
        match &self.indices {
            Some(indices) => indices[element] as u32,
            None => element as u32,
        }
    }
}

/// One texture input of a preview surface.
#[derive(Clone)]
struct Link<'a> {
    bytes: &'a [u8],
    channel: usize,
    single: bool,
    scale: f32,
    bias: f32,
    /// Identifies the file, to notice opacity read from the color map.
    origin: usize,
}
#[derive(Default)]
struct Network<'a> {
    color: Option<Link<'a>>,
    normal: Option<Link<'a>>,
    roughness: Option<Link<'a>>,
    metallic: Option<Link<'a>>,
    occlusion: Option<Link<'a>>,
    opacity: Option<Link<'a>>,
    emissive: Option<Link<'a>>,
    uv: Option<(Vec2, Vec2)>,
    varname: Option<String>,
}
#[derive(Clone)]
struct Look {
    finish: Finish,
    material_name: Option<String>,
    uv: Option<(Vec2, Vec2)>,
    varname: Option<String>,
    /// No surface shader: the display color shows through.
    plain: bool,
    textured: bool,
}
enum Input {
    None,
    Value(vt::Value),
    Output(usd::Prim, String),
}
#[derive(Clone, Default)]
struct State {
    parent: Option<usize>,
    depth: usize,
    material: Option<sdf::Path>,
    skeleton: Option<sdf::Path>,
    animation: Option<sdf::Path>,
}
struct Item {
    prim: usd::Prim,
    node: usize,
    material: Option<sdf::Path>,
    skeleton: Option<sdf::Path>,
    animation: Option<sdf::Path>,
}
struct Skeleton {
    names: BTreeMap<String, usize>,
    nodes: Vec<usize>,
    binds: Vec<Mat4>,
}
struct UsdBlendKey {
    name: String,
    weight: f64,
    point_indices: Option<Vec<usize>>,
    offsets: Vec<Vec3>,
    normal_offsets: Option<Vec<Vec3>>,
}
struct UsdBlendChannel {
    name: String,
    thresholds: Vec<f64>,
}
struct MeshBlend {
    node: usize,
    skeleton: Option<String>,
    animation: Option<sdf::Path>,
    channels: Vec<UsdBlendChannel>,
}

/// Interpolate between progressive in-between targets on the corresponding side
/// of the implicit zero key (matching FBX progressive blend shape semantics).
fn effective_progressive(keys: &[f64], weight: f64, out: &mut [f32]) {
    out.fill(0.);
    if weight == 0. || keys.is_empty() {
        return;
    }
    let zero = keys.partition_point(|&x| x < 0.);
    let (start, step, end) = if weight > 0. {
        (zero as isize, 1, keys.len() as isize)
    } else {
        (zero as isize - 1, -1, -1)
    };
    if start == end {
        let first = if weight > 0. { keys.len() - 1 } else { 0 };
        out[first] = (weight / keys[first]) as f32;
        return;
    }
    let mut to = start;
    while to + step != end && keys[to as usize].abs() <= weight.abs() {
        to += step;
    }
    let a = if to == start {
        0.
    } else {
        keys[(to - step) as usize]
    };
    let t = ((weight - a) / (keys[to as usize] - a)) as f32;
    if to != start {
        out[(to - step) as usize] = 1. - t;
    }
    out[to as usize] = t;
}

struct Scene<'a> {
    stage: &'a usd::Stage,
    files: &'a Files,
    file: &'a str,
    settings: &'a Value,
    prims: usize,
    meshes: usize,
    items: Vec<Item>,
    rigs: Vec<(sdf::Path, usize, Option<sdf::Path>)>,
    skeletons: BTreeMap<String, Skeleton>,
    blends: Vec<MeshBlend>,
    skins: BTreeMap<(String, Vec<usize>, [u32; 16]), usize>,
    looks: BTreeMap<String, Look>,
    names: BTreeMap<String, String>,
    omitted: BTreeSet<String>,
    sampled: bool,
    subdivided: bool,
    fanned: bool,
}

impl<'a> Scene<'a> {
    fn prim(&self, path: &sdf::Path) -> Result<usd::Prim> {
        self.stage.prim(path.clone()).map_err(fail)
    }
    /// The default value, or the earliest sample when no default is authored.
    fn read(&mut self, prim: &usd::Prim, name: &str) -> Result<Option<vt::Value>> {
        let attribute = prim.attribute(name);
        match attribute.get::<vt::Value>().map_err(fail)? {
            None | Some(vt::Value::ValueBlock) => {
                let value = attribute
                    .get_at::<vt::Value>(usd::TimeCode::EARLIEST)
                    .map_err(fail)?
                    .filter(|v| !matches!(v, vt::Value::ValueBlock));
                self.sampled |= value.is_some();
                Ok(value)
            }
            value => Ok(value),
        }
    }
    fn target(&self, prim: &usd::Prim, name: &str) -> Result<Option<sdf::Path>> {
        Ok(prim
            .relationship(name)
            .targets()
            .map_err(fail)?
            .into_iter()
            .next())
    }
    fn kind(&self, prim: &usd::Prim) -> Result<String> {
        Ok(prim
            .type_name()
            .map_err(fail)?
            .map(|t| t.as_str().to_string())
            .unwrap_or_default())
    }
    fn label(prim: &usd::Prim) -> String {
        short(prim.path().name().unwrap_or(""))
    }

    /// The ordered transform ops of one prim as a matrix. The flag reports
    /// `!resetXformStack!`, which detaches the prim from its parents.
    fn local(&mut self, prim: &usd::Prim) -> Result<Option<(Mat4, bool)>> {
        let Some(order) = self.read(prim, "xformOpOrder")?.as_ref().and_then(tokens) else {
            return Ok(None);
        };
        ensure!(
            order.len() <= MAX_OPS,
            "{} lists more than {MAX_OPS} transform ops",
            Self::label(prim)
        );
        let mut total = DMat4::IDENTITY;
        let mut reset = false;
        for op in &order {
            if op == "!resetXformStack!" {
                reset = true;
                total = DMat4::IDENTITY;
                continue;
            }
            let (name, invert) = match op.strip_prefix("!invert!") {
                Some(name) => (name, true),
                None => (op.as_str(), false),
            };
            let kind = name
                .strip_prefix("xformOp:")
                .and_then(|k| k.split(':').next())
                .unwrap_or("");
            let value = self.read(prim, name)?;
            let turn = |axis: u8, degrees: f64| match axis {
                b'X' => DMat4::from_rotation_x(degrees.to_radians()),
                b'Y' => DMat4::from_rotation_y(degrees.to_radians()),
                _ => DMat4::from_rotation_z(degrees.to_radians()),
            };
            let step = match (kind, &value) {
                (_, None) => Some(DMat4::IDENTITY),
                ("translate", Some(v)) => triple(v).map(DMat4::from_translation),
                ("scale", Some(v)) => triple(v).map(DMat4::from_scale),
                ("rotateX" | "rotateY" | "rotateZ", Some(v)) => {
                    number(v).map(|angle| turn(kind.as_bytes()[6], angle))
                }
                (
                    "rotateXYZ" | "rotateXZY" | "rotateYXZ" | "rotateYZX" | "rotateZXY"
                    | "rotateZYX",
                    Some(v),
                ) => triple(v).map(|angles| {
                    // The first named axis is applied first.
                    kind.as_bytes()[6..].iter().fold(DMat4::IDENTITY, |m, &axis| {
                        turn(axis, angles[(axis - b'X') as usize]) * m
                    })
                }),
                ("orient", Some(v)) => rotation(v).map(|q| DMat4::from_quat(q.normalize())),
                ("transform", Some(v)) => matrix(v),
                _ => bail!(
                    "{} uses the unsupported transform op {}",
                    Self::label(prim),
                    short(name)
                ),
            };
            let step = step.with_context(|| {
                format!(
                    "{} has a transform op {} of the wrong type",
                    Self::label(prim),
                    short(name)
                )
            })?;
            total *= if invert { step.inverse() } else { step };
        }
        let total = total.as_mat4();
        ensure!(
            total.is_finite(),
            "{} has a nonfinite transform",
            Self::label(prim)
        );
        Ok(Some((total, reset)))
    }

    fn node(source: &mut Source, name: &str, parent: Option<usize>, m: Mat4) -> Result<usize> {
        ensure!(
            source.rig.nodes.len() < MAX_NODES,
            "the stage has more than {MAX_NODES} transform prims and joints"
        );
        let mut node = Node {
            name: name.to_string(),
            parent,
            ..Default::default()
        };
        match decompose(m) {
            Some(rest) => node.rest = rest,
            None => node.matrix = Some(m.to_cols_array()),
        }
        source.rig.nodes.push(node);
        Ok(source.rig.nodes.len() - 1)
    }

    /// First pass: the transform hierarchy, and the meshes and skeletons
    /// with the bindings they inherit.
    fn walk(&mut self, source: &mut Source) -> Result<()> {
        let root = self.prim(&sdf::Path::abs_root())?;
        let mut stack = vec![(root, State::default(), true)];
        while let Some((prim, mut state, top)) = stack.pop() {
            self.prims += 1;
            ensure!(
                self.prims <= MAX_PRIMS && state.depth <= MAX_DEPTH,
                "the stage has more than {MAX_PRIMS} prims or nests them more than {MAX_DEPTH} deep"
            );
            if !top {
                let kind = self.kind(&prim)?;
                match kind.as_str() {
                    "Material" | "Shader" | "NodeGraph" | "GeomSubset" | "SkelAnimation"
                    | "BlendShape" | "Camera" => continue,
                    "Cube" | "Sphere" | "Cylinder" | "Cone" | "Capsule" | "Plane" | "Points"
                    | "BasisCurves" | "NurbsCurves" | "HermiteCurves" | "NurbsPatch"
                    | "PointInstancer" | "Volume" | "TetMesh" => {
                        self.omitted.insert(kind);
                        continue;
                    }
                    _ => {}
                }
                let hidden = self.read(&prim, "visibility")?.as_ref().and_then(text);
                let purpose = self.read(&prim, "purpose")?.as_ref().and_then(text);
                if hidden.as_deref() == Some("invisible")
                    || matches!(purpose.as_deref(), Some("guide" | "proxy"))
                {
                    continue;
                }
                // A binding for the preview purpose wins over the general one.
                for name in ["material:binding", "material:binding:preview"] {
                    if let Some(path) = self.target(&prim, name)? {
                        state.material = Some(path);
                    }
                }
                if let Some(path) = self.target(&prim, "skel:skeleton")? {
                    state.skeleton = Some(path);
                }
                if let Some(path) = self.target(&prim, "skel:animationSource")? {
                    state.animation = Some(path);
                }
                let local = self.local(&prim)?;
                if local.is_some() || matches!(kind.as_str(), "Xform" | "Mesh" | "SkelRoot" | "Skeleton")
                {
                    let (m, reset) = local.unwrap_or((Mat4::IDENTITY, false));
                    let parent = if reset { None } else { state.parent };
                    let node = Self::node(source, prim.path().name().unwrap_or(""), parent, m)?;
                    state.parent = Some(node);
                    if kind == "Mesh" {
                        self.items.push(Item {
                            prim: prim.clone(),
                            node,
                            material: state.material.clone(),
                            skeleton: state.skeleton.clone(),
                            animation: state.animation.clone(),
                        });
                    } else if kind == "Skeleton" {
                        self.rigs
                            .push((prim.path().clone(), node, state.animation.clone()));
                    }
                }
            }
            state.depth += 1;
            let children = prim
                .filtered_children(usd::PrimPredicate::DEFAULT_PROXIES)
                .map_err(fail)?;
            for child in children.into_iter().rev() {
                stack.push((child, state.clone(), false));
            }
        }
        Ok(())
    }

    /// Joint nodes below the skeleton prim, from its rest or bind pose.
    fn skeleton(&mut self, source: &mut Source, path: &sdf::Path, node: usize) -> Result<()> {
        let prim = self.prim(path)?;
        let label = Self::label(&prim);
        let joints = self
            .read(&prim, "joints")?
            .as_ref()
            .and_then(tokens)
            .unwrap_or_default();
        ensure!(
            joints.len() <= MAX_NODES,
            "skeleton {label} has more than {MAX_NODES} joints"
        );
        let count = joints.len();
        let list = |scene: &mut Self, name: &str| -> Result<Option<Vec<Mat4>>> {
            Ok(scene
                .read(&prim, name)?
                .as_ref()
                .and_then(matrices)
                .filter(|v| v.len() == count))
        };
        let rest = list(self, "restTransforms")?;
        let bind = list(self, "bindTransforms")?;
        if rest.is_none() && bind.is_none() && count > 0 {
            source.warnings.insert(format!(
                "Skeleton {label} has neither rest nor bind transforms for its joints. Joints start at the skeleton origin."
            ));
        }
        let mut names = BTreeMap::new();
        let mut parents = Vec::with_capacity(count);
        for (i, name) in joints.iter().enumerate() {
            ensure!(
                names.insert(name.clone(), i).is_none(),
                "skeleton {label} lists joint {} twice",
                short(name)
            );
            let parent = match name.rsplit_once('/') {
                Some((above, _)) => Some(*names.get(above).with_context(|| {
                    format!(
                        "skeleton {label} lists joint {} before its parent",
                        short(name)
                    )
                })?),
                None => None,
            };
            parents.push(parent);
        }
        // Whichever pose is missing follows from the other one.
        let mut locals = Vec::with_capacity(count);
        let mut binds = Vec::with_capacity(count);
        let mut posed = Vec::<Mat4>::with_capacity(count);
        for i in 0..count {
            let above = parents[i];
            let local = match (&rest, &bind) {
                (Some(rest), _) => rest[i],
                (None, Some(bind)) => above.map_or(bind[i], |p| bind[p].inverse() * bind[i]),
                (None, None) => Mat4::IDENTITY,
            };
            let world = above.map_or(local, |p| posed[p] * local);
            ensure!(
                local.is_finite() && world.is_finite(),
                "skeleton {label} has a nonfinite joint transform"
            );
            posed.push(world);
            binds.push(bind.as_ref().map_or(world, |b| b[i]));
            locals.push(local);
        }
        let mut nodes = Vec::with_capacity(count);
        for (i, name) in joints.iter().enumerate() {
            ensure!(
                source.rig.nodes.len() < MAX_NODES,
                "the stage has more than {MAX_NODES} transform prims and joints"
            );
            let rest = decompose(locals[i]).unwrap_or_else(|| {
                source.warnings.insert(format!(
                    "Skeleton {label} has a sheared or flattened joint. Its rest pose is approximated."
                ));
                let (scale, rotation, translation) = locals[i].to_scale_rotation_translation();
                let rotation = if rotation.is_finite() && rotation.length() > 1e-4 {
                    rotation.normalize()
                } else {
                    Quat::IDENTITY
                };
                Local {
                    translation: translation.to_array(),
                    rotation: rotation.to_array(),
                    scale: scale.to_array().map(|s| if s.is_finite() { s } else { 1. }),
                }
            });
            source.rig.nodes.push(Node {
                name: name.rsplit('/').next().unwrap_or("").to_string(),
                parent: Some(parents[i].map_or(node, |p| nodes[p])),
                rest,
                matrix: None,
            });
            nodes.push(source.rig.nodes.len() - 1);
        }
        self.skeletons.insert(
            path.as_str().to_string(),
            Skeleton {
                names,
                nodes,
                binds,
            },
        );
        Ok(())
    }

    /// Follows connections from a shader input to a value or to the shader
    /// output that drives it, through material and node graph interfaces.
    fn input(&mut self, shader: &usd::Prim, name: &str) -> Result<Input> {
        let mut prim = shader.clone();
        let mut name = format!("inputs:{name}");
        for _ in 0..MAX_LINKS {
            let links = prim
                .attribute(name.as_str())
                .connections()
                .map_err(fail)?;
            let Some(link) = links.first() else {
                return Ok(self
                    .read(&prim, &name)?
                    .map_or(Input::None, Input::Value));
            };
            let Some((owner, property)) = link.split_property() else {
                return Ok(Input::None);
            };
            let next = self.prim(&owner)?;
            if self.kind(&next)? == "Shader" {
                if let Some(output) = property.strip_prefix("outputs:") {
                    return Ok(Input::Output(next, output.to_string()));
                }
            }
            name = property.to_string();
            prim = next;
        }
        bail!(
            "shader {} is connected through more than {MAX_LINKS} links or in a loop",
            Self::label(shader)
        )
    }
    fn surface(&mut self, material: &usd::Prim) -> Result<Option<usd::Prim>> {
        let mut prim = material.clone();
        let mut name = "outputs:surface".to_string();
        for _ in 0..MAX_LINKS {
            let links = prim
                .attribute(name.as_str())
                .connections()
                .map_err(fail)?;
            let Some((owner, property)) = links.first().and_then(|l| l.split_property()) else {
                return Ok(None);
            };
            let next = self.prim(&owner)?;
            if self.kind(&next)? == "Shader" {
                return Ok(Some(next));
            }
            name = property.to_string();
            prim = next;
        }
        Ok(None)
    }
    fn identifier(&mut self, shader: &usd::Prim) -> Result<String> {
        Ok(self
            .read(shader, "info:id")?
            .as_ref()
            .and_then(text)
            .unwrap_or_default())
    }

    /// A `UsdUVTexture` output as a file in the archive and one channel.
    fn texture(
        &mut self,
        source: &mut Source,
        shader: &usd::Prim,
        output: &str,
        id: &str,
        key: &str,
        network: &mut Network<'a>,
    ) -> Result<Option<Link<'a>>> {
        let kind = self.identifier(shader)?;
        if kind != "UsdUVTexture" {
            source.warnings.insert(format!(
                "{id} drives {key} with a {} shader, which is not read. Supply settings.materials.{id}.{key}.",
                short(&kind)
            ));
            return Ok(None);
        }
        let Some(vt::Value::AssetPath(asset)) = self.read(shader, "inputs:file")? else {
            return Ok(None);
        };
        let files = self.files;
        let bytes = asset
            .resolved_path()
            .and_then(|path| files.get(path.trim_start_matches('/')))
            .map(Vec::as_slice)
            .or_else(|| lookup(files, self.file, asset.asset_path()));
        let Some(bytes) = bytes else {
            source.warnings.insert(format!(
                "{id} has an unresolved {key} map {}. Import a USDZ or ZIP with its textures, or supply settings.materials.{id}.{key}.",
                short(asset.asset_path())
            ));
            return Ok(None);
        };
        let channel = match output {
            "g" => 1,
            "b" => 2,
            "a" => 3,
            _ => 0,
        };
        let scale = self.read(shader, "inputs:scale")?.as_ref().and_then(quad);
        let bias = self.read(shader, "inputs:bias")?.as_ref().and_then(quad);
        // Texture coordinates: an optional 2D transform, then a primvar reader.
        let mut reader = self.input(shader, "st")?;
        for _ in 0..2 {
            let Input::Output(node, _) = &reader else { break };
            let node = node.clone();
            match self.identifier(&node)?.as_str() {
                "UsdTransform2d" => {
                    let scale = match self.input(&node, "scale")? {
                        Input::Value(v) => pair(&v).unwrap_or(Vec2::ONE),
                        _ => Vec2::ONE,
                    };
                    let offset = match self.input(&node, "translation")? {
                        Input::Value(v) => pair(&v).unwrap_or(Vec2::ZERO),
                        _ => Vec2::ZERO,
                    };
                    let turned = match self.input(&node, "rotation")? {
                        Input::Value(v) => number(&v).is_some_and(|angle| angle != 0.),
                        _ => false,
                    };
                    if turned {
                        source.warnings.insert(format!(
                            "{id} rotates its texture coordinates, which is not applied."
                        ));
                    }
                    if network.uv.is_none() && (scale != Vec2::ONE || offset != Vec2::ZERO) {
                        ensure!(
                            scale.is_finite() && offset.is_finite(),
                            "{id} has a nonfinite texture transform"
                        );
                        network.uv = Some((scale, offset));
                    }
                    reader = self.input(&node, "in")?;
                }
                "UsdPrimvarReader_float2" => {
                    if let Input::Value(v) = self.input(&node, "varname")? {
                        if network.varname.is_none() {
                            network.varname = text(&v).filter(|n| n.len() <= 256);
                        }
                    }
                    break;
                }
                _ => break,
            }
        }
        Ok(Some(Link {
            bytes,
            channel,
            single: matches!(output, "r" | "g" | "b" | "a"),
            scale: scale.map_or(1., |s| s[channel]),
            bias: bias.map_or(0., |b| b[channel]),
            origin: bytes.as_ptr() as usize,
        }))
    }

    /// A bound material as a cooked finish. Only `UsdPreviewSurface` is read.
    fn look(&mut self, source: &mut Source, path: Option<&sdf::Path>) -> Result<Look> {
        let prim = match path {
            Some(path) => Some(self.prim(path)?),
            None => None,
        };
        // Every instance of a prototype shares the prototype's material.
        let shared = match &prim {
            Some(prim) => prim.prim_in_prototype().map_err(fail)?,
            None => None,
        };
        let key = shared
            .as_ref()
            .or(prim.as_ref())
            .map_or(String::new(), |p| p.path().as_str().to_string());
        if let Some(look) = self.looks.get(&key) {
            return Ok(look.clone());
        }
        ensure!(
            self.looks.len() < MAX_MATERIALS,
            "the stage binds more than {MAX_MATERIALS} materials"
        );
        let base = prim
            .as_ref()
            .and_then(|p| p.path().name().map(str::to_string))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "default".to_string());
        let mut id = base.clone();
        for k in 2.. {
            if self.names.get(&id).is_none_or(|owner| *owner == key) {
                break;
            }
            id = format!("{base}-{k}");
        }
        self.names.insert(id.clone(), key.clone());
        let mut finish = Finish {
            roughness: 0.5,
            ..Default::default()
        };
        let mut network = Network::default();
        let mut threshold = 0.;
        let mut plain = true;
        let shader = match &prim {
            Some(material) if self.kind(material)? == "Material" => self.surface(material)?,
            Some(_) => {
                source.warnings.insert(format!(
                    "{id} is bound as a material but is not a Material prim."
                ));
                None
            }
            None => None,
        };
        let shader = match shader {
            Some(shader) => {
                let kind = self.identifier(&shader)?;
                if kind == "UsdPreviewSurface" {
                    Some(shader)
                } else {
                    source.warnings.insert(format!(
                        "{id} uses the surface shader {}. Only UsdPreviewSurface is read, so it imports plain.",
                        short(&kind)
                    ));
                    None
                }
            }
            None => {
                if prim.is_some() {
                    source.warnings.insert(format!(
                        "{id} has no universal surface output. It imports plain."
                    ));
                }
                None
            }
        };
        if let Some(shader) = shader {
            plain = false;
            let unit = |v: f64| (v as f32).clamp(0., 1.);
            finish.color = [0.18, 0.18, 0.18, 1.];
            match self.input(&shader, "diffuseColor")? {
                Input::Value(v) => {
                    if let Some(c) = triple(&v) {
                        finish.color = [unit(c.x), unit(c.y), unit(c.z), 1.];
                    }
                }
                Input::Output(node, output) => {
                    network.color =
                        self.texture(source, &node, &output, &id, "color", &mut network)?;
                }
                Input::None => {}
            }
            match self.input(&shader, "emissiveColor")? {
                Input::Value(v) => {
                    if let Some(c) = triple(&v) {
                        finish.glow = c.to_array().map(|x| (x as f32).clamp(0., 128.));
                    }
                }
                Input::Output(node, output) => {
                    network.emissive =
                        self.texture(source, &node, &output, &id, "emissive", &mut network)?;
                }
                Input::None => {}
            }
            match self.input(&shader, "normal")? {
                Input::Output(node, output) => {
                    network.normal =
                        self.texture(source, &node, &output, &id, "normal", &mut network)?;
                }
                _ => {}
            }
            let mut opacity = 1.;
            for (name, key) in [
                ("roughness", "roughness"),
                ("metallic", "metallic"),
                ("occlusion", "occlusion"),
                ("opacity", "alpha"),
                ("opacityThreshold", ""),
            ] {
                match self.input(&shader, name)? {
                    Input::Value(v) => {
                        let Some(v) = number(&v).map(unit) else { continue };
                        match name {
                            "roughness" => finish.roughness = v,
                            "metallic" => finish.metallic = v,
                            "opacity" => opacity = v,
                            "opacityThreshold" => threshold = v,
                            _ => {}
                        }
                    }
                    Input::Output(node, output) if !key.is_empty() => {
                        let link = self.texture(source, &node, &output, &id, key, &mut network)?;
                        match name {
                            "roughness" => network.roughness = link,
                            "metallic" => network.metallic = link,
                            "occlusion" => network.occlusion = link,
                            _ => network.opacity = link,
                        }
                    }
                    _ => {}
                }
            }
            finish.color[3] = opacity;
            if let Input::Value(v) = self.input(&shader, "useSpecularWorkflow")? {
                if number(&v).is_some_and(|flag| flag != 0.) {
                    source.warnings.insert(format!(
                        "{id} uses the specular workflow. Its specular color is not read."
                    ));
                }
            }
        }
        let files = self.files;
        let file = self.file;
        let settings = self.settings;
        let given = |key: &str| {
            settings["maps"].get(key).is_some()
                || settings["materials"]
                    .get(&id)
                    .and_then(|v| v.get(key))
                    .is_some()
        };
        // Opacity read from the alpha of the color map keeps that one image.
        let shared = match (&network.color, &network.opacity) {
            (Some(color), Some(opacity)) => color.origin == opacity.origin && opacity.channel == 3,
            _ => false,
        };
        let (mut maps, base) = maps::load(source, settings, &id, |source| {
            let image = |source: &mut Source, link: &Option<Link>, key: &str| {
                let Some(link) = link.as_ref().filter(|_| !given(key)) else {
                    return Ok::<_, anyhow::Error>(None);
                };
                let mut image = source.decode(link.bytes)?;
                if link.single || key != "color" && key != "normal" && key != "emissive" {
                    for p in image.pixels_mut() {
                        let v = p[link.channel] as f32 / 255. * link.scale + link.bias;
                        let v = (v.clamp(0., 1.) * 255.).round() as u8;
                        *p = Rgba([v, v, v, 255]);
                    }
                }
                Ok(Some(image))
            };
            let mut maps = maps::Textures::default();
            maps.data.color = image(source, &network.color, "color")?;
            maps.data.normal = image(source, &network.normal, "normal")?;
            maps.data.roughness = image(source, &network.roughness, "roughness")?;
            maps.data.metallic = image(source, &network.metallic, "metallic")?;
            maps.data.ao = image(source, &network.occlusion, "occlusion")?;
            maps.emissive = image(source, &network.emissive, "emissive")?;
            if shared && maps.data.color.is_some() {
                maps.alpha = true;
            } else {
                maps.data.alpha = image(source, &network.opacity, "alpha")?;
            }
            maps.override_maps(source, files, file, settings, &id)?;
            Ok(maps)
        })?;
        if base.as_ref().unwrap_or(&maps).data.color.is_some() {
            finish.color[..3].fill(1.);
        }
        if maps.data.alpha.is_some() {
            maps.alpha = true;
        }
        if maps.alpha {
            finish.color[3] = 1.;
        }
        if maps.alpha || finish.color[3] < 0.999 {
            if threshold > 0. {
                finish.cutoff = threshold;
            } else {
                finish.blend = true;
            }
        }
        if maps.data.roughness.is_some() {
            finish.roughness = 1.;
        }
        if maps.data.metallic.is_some() {
            finish.metallic = 1.;
        }
        if maps.emissive.is_some() && Vec3::from_array(finish.glow).max_element() < 0.001 {
            finish.glow = [1.; 3];
        }
        if maps.data.color.is_none() && !plain {
            source.warnings.insert(format!("{id} uses solid base color"));
        }
        let textured = maps.data.color.is_some() || maps.emissive.is_some();
        let finish = maps.cook(source, finish, settings, &id, base)?;
        let look = Look {
            finish,
            material_name: prim.is_some().then(|| id.clone()),
            uv: network.uv,
            varname: network.varname,
            plain,
            textured,
        };
        self.looks.insert(key, look.clone());
        Ok(look)
    }

    /// A primvar with its interpolation and optional indices. One whose size
    /// does not match the topology is reported and ignored.
    #[allow(clippy::too_many_arguments)]
    fn primvar<T: Copy>(
        &mut self,
        source: &mut Source,
        prim: &usd::Prim,
        name: &str,
        fallback: Mode,
        convert: fn(&vt::Value) -> Option<Vec<T>>,
        sizes: [usize; 3],
    ) -> Result<Option<Primvar<T>>> {
        let Some(values) = self.read(prim, name)?.as_ref().and_then(convert) else {
            return Ok(None);
        };
        let mode = prim
            .attribute(name)
            .metadata::<vt::Value>("interpolation")
            .map_err(fail)?
            .as_ref()
            .and_then(text);
        let mode = match mode.as_deref() {
            Some("constant") => Mode::Constant,
            Some("uniform") => Mode::Uniform,
            Some("vertex" | "varying") => Mode::Vertex,
            Some("faceVarying") => Mode::FaceVarying,
            _ => fallback,
        };
        let indices = match name.starts_with("primvars:") {
            true => self
                .read(prim, &format!("{name}:indices"))?
                .as_ref()
                .and_then(ints),
            false => None,
        };
        let [faces, points, corners] = sizes;
        let needed = match mode {
            Mode::Constant => 1,
            Mode::Uniform => faces,
            Mode::Vertex => points,
            Mode::FaceVarying => corners,
        };
        let length = indices.as_ref().map_or(values.len(), Vec::len);
        let valid = length >= needed
            && indices
                .as_ref()
                .is_none_or(|list| list.iter().all(|&i| i >= 0 && (i as usize) < values.len()))
            && values.len() < NONE as usize;
        if !valid {
            source.warnings.insert(format!(
                "{} has a {} primvar whose size does not match the mesh. It is ignored.",
                Self::label(prim),
                short(name.trim_start_matches("primvars:"))
            ));
            return Ok(None);
        }
        Ok(Some(Primvar {
            values,
            indices,
            mode,
        }))
    }

    fn skin(
        &mut self,
        source: &mut Source,
        path: &str,
        order: Option<Vec<usize>>,
        geometry: Mat4,
    ) -> Result<(usize, usize)> {
        let skeleton = &self.skeletons[path];
        let order = order.unwrap_or_else(|| (0..skeleton.nodes.len()).collect());
        let key = (
            path.to_string(),
            order.clone(),
            geometry.to_cols_array().map(f32::to_bits),
        );
        if let Some(&index) = self.skins.get(&key) {
            return Ok((index, order.len()));
        }
        let mut skin = Skin {
            joints: vec![],
            inverse: vec![],
        };
        for &joint in &order {
            let inverse = skeleton.binds[joint].inverse() * geometry;
            ensure!(
                inverse.is_finite(),
                "a skeleton bind transform cannot be inverted"
            );
            skin.joints.push(skeleton.nodes[joint]);
            skin.inverse.push(inverse.to_cols_array());
        }
        ensure!(
            source.rig.skins.len() < MAX_NODES,
            "the stage has more than {MAX_NODES} skin bindings"
        );
        source.rig.skins.push(skin);
        self.skins.insert(key, source.rig.skins.len() - 1);
        Ok((source.rig.skins.len() - 1, order.len()))
    }

    fn mesh(&mut self, source: &mut Source, item: &Item) -> Result<()> {
        let prim = &item.prim;
        let label = Self::label(prim);
        let index = self.meshes;
        self.meshes += 1;
        if !include_node(self.settings, prim.path().name().unwrap_or(""), index) {
            return Ok(());
        }
        let Some(points) = self.read(prim, "points")?.as_ref().and_then(triples) else {
            return Ok(());
        };
        let counts = self.read(prim, "faceVertexCounts")?.as_ref().and_then(ints);
        let corners = self.read(prim, "faceVertexIndices")?.as_ref().and_then(ints);
        let (Some(counts), Some(corners)) = (counts, corners) else {
            return Ok(());
        };
        ensure!(
            points.len() <= MAX_POINTS && corners.len() <= 4 * MAX_POINTS,
            "mesh {label} has too many points or face corners"
        );
        let mut total = 0usize;
        let mut triangles = 0usize;
        for &count in &counts {
            ensure!(
                (0..=MAX_CORNERS as i64).contains(&count),
                "mesh {label} has a face with {count} corners. Faces may have up to {MAX_CORNERS}"
            );
            total += count as usize;
            triangles += (count as usize).saturating_sub(2);
        }
        ensure!(
            total == corners.len(),
            "mesh {label} lists {} face corners but its face counts need {total}",
            corners.len()
        );
        ensure!(
            corners
                .iter()
                .all(|&i| i >= 0 && (i as usize) < points.len()),
            "mesh {label} has a face corner outside its points"
        );
        ensure!(
            triangles <= MAX_TRIANGLES - source.triangles.min(MAX_TRIANGLES),
            "expanded geometry exceeds import capacity"
        );
        let left = self
            .read(prim, "orientation")?
            .as_ref()
            .and_then(text)
            .is_some_and(|o| o == "leftHanded");
        let smooth = self
            .read(prim, "subdivisionScheme")?
            .as_ref()
            .and_then(text)
            .is_none_or(|scheme| scheme != "none");
        self.subdivided |= smooth;
        let mut skipped = vec![false; counts.len()];
        if let Some(holes) = self.read(prim, "holeIndices")?.as_ref().and_then(ints) {
            for hole in holes {
                if let Some(flag) = usize::try_from(hole).ok().and_then(|i| skipped.get_mut(i)) {
                    *flag = true;
                }
            }
        }

        // Material slots: the mesh binding, then each bound face subset.
        let mut looks = vec![self.look(source, item.material.as_ref())?];
        let mut slots = vec![0u32; counts.len()];
        let children = prim
            .filtered_children(usd::PrimPredicate::DEFAULT_PROXIES)
            .map_err(fail)?;
        let mut subsets = 0;
        for child in children {
            if self.kind(&child)? != "GeomSubset" {
                continue;
            }
            subsets += 1;
            ensure!(
                subsets <= MAX_SUBSETS,
                "mesh {label} has more than {MAX_SUBSETS} subsets"
            );
            let element = self.read(&child, "elementType")?.as_ref().and_then(text);
            let mut bound = self.target(&child, "material:binding:preview")?;
            if bound.is_none() {
                bound = self.target(&child, "material:binding")?;
            }
            let (Some(bound), true) = (bound, element.is_none_or(|e| e == "face")) else {
                continue;
            };
            let Some(faces) = self.read(&child, "indices")?.as_ref().and_then(ints) else {
                continue;
            };
            let look = self.look(source, Some(&bound))?;
            let slot = looks.len() as u32;
            looks.push(look);
            for face in faces {
                if let Some(entry) = usize::try_from(face).ok().and_then(|i| slots.get_mut(i)) {
                    *entry = slot;
                }
            }
        }

        let sizes = [counts.len(), points.len(), corners.len()];
        let mut normals = self.primvar(source, prim, "primvars:normals", Mode::Vertex, triples, sizes)?;
        if normals.is_none() {
            normals = self.primvar(source, prim, "normals", Mode::Vertex, triples, sizes)?;
        }
        let named = looks.iter().find_map(|l| l.varname.clone());
        let mut uvs = None;
        for name in named
            .iter()
            .map(String::as_str)
            .chain(["st", "UVMap", "st0", "uv", "map1"])
        {
            uvs = self.primvar(
                source,
                prim,
                &format!("primvars:{name}"),
                Mode::FaceVarying,
                pairs,
                sizes,
            )?;
            if uvs.is_some() {
                break;
            }
        }
        if uvs.is_none() && looks.iter().any(|l| l.textured) {
            source.warnings.insert(format!(
                "Textured mesh {label} has no texture coordinate primvar. It samples the texture origin."
            ));
        }
        let (mut colors, mut opacities) = (None, None);
        if looks.iter().any(|l| l.plain) {
            colors = self.primvar(
                source,
                prim,
                "primvars:displayColor",
                Mode::Constant,
                triples,
                sizes,
            )?;
            opacities = self.primvar(
                source,
                prim,
                "primvars:displayOpacity",
                Mode::Constant,
                floats,
                sizes,
            )?;
        }

        // Skin binding: per point influences against the bound skeleton.
        let mut skin = None;
        let mut influences = None;
        let bound = item
            .skeleton
            .as_ref()
            .map(|p| p.as_str().to_string())
            .filter(|p| self.skeletons.contains_key(p));
        if let Some(path) = bound {
            let joints = self
                .read(prim, "primvars:skel:jointIndices")?
                .as_ref()
                .and_then(ints);
            let weights = self
                .read(prim, "primvars:skel:jointWeights")?
                .as_ref()
                .and_then(floats);
            if let (Some(joints), Some(weights)) = (joints, weights) {
                let attribute = prim.attribute("primvars:skel:jointIndices");
                let width = attribute
                    .metadata::<vt::Value>("elementSize")
                    .map_err(fail)?
                    .as_ref()
                    .and_then(number)
                    .unwrap_or(1.) as usize;
                let constant = attribute
                    .metadata::<vt::Value>("interpolation")
                    .map_err(fail)?
                    .as_ref()
                    .and_then(text)
                    .is_some_and(|mode| mode == "constant");
                let needed = width.saturating_mul(if constant { 1 } else { points.len() });
                ensure!(
                    (1..=MAX_INFLUENCES).contains(&width)
                        && joints.len() == weights.len()
                        && joints.len() >= needed,
                    "mesh {label} has joint indices and weights that do not match its points"
                );
                let order = match self.read(prim, "skel:joints")?.as_ref().and_then(tokens) {
                    Some(names) => {
                        ensure!(
                            names.len() <= MAX_NODES,
                            "mesh {label} lists too many joints"
                        );
                        let skeleton = &self.skeletons[&path];
                        Some(
                            names
                                .iter()
                                .map(|name| {
                                    skeleton.names.get(name).copied().with_context(|| {
                                        format!(
                                            "mesh {label} is bound to joint {}, which its skeleton lacks",
                                            short(name)
                                        )
                                    })
                                })
                                .collect::<Result<Vec<_>>>()?,
                        )
                    }
                    None => None,
                };
                let geometry = self
                    .read(prim, "primvars:skel:geomBindTransform")?
                    .as_ref()
                    .and_then(matrix)
                    .map_or(Mat4::IDENTITY, |m| m.as_mat4());
                ensure!(
                    geometry.is_finite(),
                    "mesh {label} has a nonfinite bind transform"
                );
                let (index, count) = self.skin(source, &path, order, geometry)?;
                ensure!(
                    joints.iter().all(|&j| j >= 0 && j <= u16::MAX as i64),
                    "mesh {label} has an invalid joint index"
                );
                skin = Some(index);
                influences = Some((joints, weights, width, constant, count));
            }
        }
        let (blend_keys, blend_channels) =
            self.read_blend_shapes(source, prim, &label, points.len())?;

        // Without authored normals a subdivision cage is smooth and a
        // polygon mesh is faceted.
        let mut rounded = Vec::new();
        if normals.is_none() && smooth {
            rounded = vec![Vec3::ZERO; points.len()];
            let mut start = 0;
            for &count in &counts {
                let face = &corners[start..start + count as usize];
                start += count as usize;
                let mut normal = Vec3::ZERO;
                for (i, &a) in face.iter().enumerate() {
                    let (a, b) = (points[a as usize], points[face[(i + 1) % face.len()] as usize]);
                    normal += Vec3::new(
                        (a.y - b.y) * (a.z + b.z),
                        (a.z - b.z) * (a.x + b.x),
                        (a.x - b.x) * (a.y + b.y),
                    );
                }
                for &corner in face {
                    rounded[corner as usize] += if left { -normal } else { normal };
                }
            }
        }

        struct Part {
            remap: HashMap<[u32; 5], u32>,
            vertices: Vec<ModelVertex>,
            indices: Vec<u32>,
            points: Vec<usize>,
            base_normals: Vec<Vec3>,
        }
        let mut parts = looks
            .iter()
            .map(|_| Part {
                remap: HashMap::new(),
                vertices: vec![],
                indices: vec![],
                points: vec![],
                base_normals: vec![],
            })
            .collect::<Vec<_>>();
        let mut outline = Vec::new();
        let mut order = Vec::new();
        let mut start = 0;
        for (face, &count) in counts.iter().enumerate() {
            let first = start;
            start += count as usize;
            if count < 3 || skipped[face] {
                continue;
            }
            let slot = slots[face] as usize;
            let look = &looks[slot];
            let part = &mut parts[slot];
            outline.clear();
            outline.extend(
                corners[first..start]
                    .iter()
                    .map(|&i| points[i as usize]),
            );
            self.fanned |= !obj_scene::triangulate(&outline, &mut order);
            for triangle in &order {
                let triangle = if left {
                    [triangle[0], triangle[2], triangle[1]]
                } else {
                    *triangle
                };
                let [a, b, c] = triangle.map(|k| outline[k]);
                let facet = (b - a).cross(c - a);
                for k in triangle {
                    let corner = first + k;
                    let point = corners[corner] as usize;
                    let pick = |slot: Option<u32>| slot.unwrap_or(NONE);
                    let key = [
                        point as u32,
                        pick(normals.as_ref().map(|n| n.slot(face, point, corner))),
                        pick(uvs.as_ref().map(|n| n.slot(face, point, corner))),
                        pick(
                            colors
                                .as_ref()
                                .filter(|_| look.plain)
                                .map(|n| n.slot(face, point, corner)),
                        ),
                        if normals.is_none() && !smooth {
                            face as u32
                        } else {
                            NONE
                        },
                    ];
                    if let Some(&known) = part.remap.get(&key) {
                        part.indices.push(known);
                        continue;
                    }
                    ensure!(
                        part.vertices.len() < MAX_VERTICES - source.vertices.min(MAX_VERTICES),
                        "too many input vertices"
                    );
                    let normal = match &normals {
                        Some(list) => {
                            let n = list.values[key[1] as usize];
                            if left { -n } else { n }
                        }
                        None if smooth => rounded[point],
                        None => facet,
                    };
                    let uv = match &uvs {
                        Some(list) => {
                            let mut uv = list.values[key[2] as usize];
                            if let Some((scale, offset)) = look.uv {
                                uv = uv * scale + offset;
                            }
                            // The cooked convention has V increasing downwards.
                            Vec2::new(uv.x, 1. - uv.y)
                        }
                        None => Vec2::ZERO,
                    };
                    let mut vertex = ModelVertex::new(points[point], normal, uv);
                    if look.plain {
                        let unit = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
                        if let Some(list) = &colors {
                            let c = list.values[key[3] as usize];
                            vertex.color = [unit(c.x), unit(c.y), unit(c.z), 255];
                        }
                        if let Some(list) = &opacities {
                            vertex.color[3] =
                                unit(list.values[list.slot(face, point, corner) as usize]);
                        }
                    }
                    if let Some((joints, amounts, width, constant, joint_count)) = &influences {
                        let base = if *constant { 0 } else { point * width };
                        weights(
                            &mut vertex,
                            (base..base + width).map(|i| (joints[i] as u16, amounts[i])),
                            *joint_count,
                        )
                        .with_context(|| format!("mesh {label}"))?;
                    }
                    let known = part.vertices.len() as u32;
                    part.remap.insert(key, known);
                    part.indices.push(known);
                    part.vertices.push(vertex);
                    if !blend_keys.is_empty() {
                        part.points.push(point);
                        part.base_normals.push(normal);
                    }
                }
            }
        }
        if !blend_keys.is_empty() {
            let total_vertices: usize = parts.iter().map(|p| p.vertices.len()).sum();
            source.check_morph_budget(blend_keys.len(), total_vertices)?;
            source.register_morphs(item.node, blend_keys.iter().map(|k| (k.name.as_str(), 0.)))?;
            self.blends.push(MeshBlend {
                node: item.node,
                skeleton: item.skeleton.as_ref().map(|p| p.as_str().to_string()),
                animation: item.animation.clone(),
                channels: blend_channels,
            });
        }
        let sparse_maps: Vec<Option<HashMap<usize, usize>>> = blend_keys
            .iter()
            .map(|k| {
                k.point_indices.as_ref().map(|ids| {
                    ids.iter()
                        .enumerate()
                        .map(|(slot, &pt)| (pt, slot))
                        .collect()
                })
            })
            .collect();
        for (part, look) in parts.into_iter().zip(&looks) {
            let targets = if !blend_keys.is_empty() && !part.indices.is_empty() {
                let mut rows = Vec::with_capacity(blend_keys.len());
                for (key, sparse) in blend_keys.iter().zip(&sparse_maps) {
                    let mut row = Vec::with_capacity(part.vertices.len());
                    for (&pt, &base_n) in part.points.iter().zip(&part.base_normals) {
                        let slot = match sparse {
                            Some(map) => map.get(&pt).copied(),
                            None => Some(pt),
                        };
                        let mut d = RawDelta::default();
                        if let Some(i) = slot {
                            d.position = key.offsets[i];
                            if let Some(n_offs) = &key.normal_offsets {
                                let rest = base_n.normalize_or(Vec3::Y);
                                let n_delta = if left { -n_offs[i] } else { n_offs[i] };
                                let shaped = (base_n + n_delta).normalize_or(rest);
                                d.normal = shaped - rest;
                            }
                        }
                        row.push(d);
                    }
                    if key.normal_offsets.is_none() && normals.is_none() {
                        morph::generate_normals(&part.vertices, &part.indices, &mut row);
                    }
                    rows.push(row);
                }
                rows
            } else {
                vec![]
            };
            source.add(RawPiece {
                tress: None,
                vertices: part.vertices,
                targets,
                indices: part.indices,
                node: Some(item.node),
                skin,
                material: look.finish.clone(),
                material_name: look.material_name.clone(),
            })?;
        }
        Ok(())
    }

    fn read_blend_shapes(
        &mut self,
        source: &mut Source,
        prim: &usd::Prim,
        label: &str,
        point_count: usize,
    ) -> Result<(Vec<UsdBlendKey>, Vec<UsdBlendChannel>)> {
        let shape_names = self
            .read(prim, "skel:blendShapes")?
            .as_ref()
            .and_then(tokens)
            .unwrap_or_default();
        let target_paths = prim
            .relationship("skel:blendShapeTargets")
            .targets()
            .map_err(fail)?;
        if shape_names.is_empty() && target_paths.is_empty() {
            return Ok((vec![], vec![]));
        }
        if self.settings["morphs"].as_bool() == Some(false) {
            source
                .warnings
                .insert("Morphs disabled by settings. Geometry uses the base shape.".into());
            return Ok((vec![], vec![]));
        }
        ensure!(
            shape_names.len() == target_paths.len(),
            "mesh {label} lists {} blendShapes but {} blendShapeTargets",
            shape_names.len(),
            target_paths.len()
        );
        ensure!(
            shape_names.len() <= MAX_MORPH_TARGETS,
            "mesh {label} lists more than {MAX_MORPH_TARGETS} blend shapes"
        );
        let limit = world::visual::MORPH_LIMIT as f64;
        let mut keys = Vec::new();
        let mut channels = Vec::new();
        for (shape_name, target_path) in shape_names.into_iter().zip(target_paths) {
            if source
                .morph_keep
                .as_ref()
                .is_some_and(|keep| !keep.contains(&shape_name))
            {
                continue;
            }
            let bs = self.prim(&target_path)?;
            let bs_label = Self::label(&bs);
            ensure!(
                self.kind(&bs)? == "BlendShape",
                "mesh {label} blendShapeTarget {bs_label} is not a BlendShape prim"
            );
            let point_indices = match self.read(&bs, "pointIndices")?.as_ref().and_then(ints) {
                Some(raw) => {
                    ensure!(
                        raw.len() <= point_count,
                        "blend shape {bs_label} has more pointIndices than mesh points"
                    );
                    let mut out = Vec::with_capacity(raw.len());
                    for idx in raw {
                        ensure!(
                            idx >= 0 && (idx as usize) < point_count,
                            "blend shape {bs_label} has a pointIndex outside the mesh"
                        );
                        out.push(idx as usize);
                    }
                    Some(out)
                }
                None => None,
            };
            let expected = point_indices.as_ref().map_or(point_count, Vec::len);
            let offsets = self
                .read(&bs, "offsets")?
                .as_ref()
                .and_then(triples)
                .with_context(|| format!("blend shape {bs_label} is missing offsets"))?;
            ensure!(
                offsets.len() == expected,
                "blend shape {bs_label} has {} offsets, expected {expected}",
                offsets.len()
            );
            ensure!(
                offsets
                    .iter()
                    .all(|v| v.is_finite() && v.abs().max_element() <= 1e10),
                "blend shape {bs_label} has nonfinite or out-of-range offsets"
            );
            let normal_offsets = match self.read(&bs, "normalOffsets")? {
                Some(v) => {
                    let list = triples(&v).with_context(|| {
                        format!("blend shape {bs_label} has invalid normalOffsets")
                    })?;
                    ensure!(
                        list.len() == expected,
                        "blend shape {bs_label} has {} normalOffsets, expected {expected}",
                        list.len()
                    );
                    ensure!(
                        list.iter()
                            .all(|n| n.is_finite() && n.abs().max_element() <= 1e6),
                        "blend shape {bs_label} has nonfinite normalOffsets"
                    );
                    Some(list)
                }
                None => None,
            };
            let mut channel_keys = Vec::new();
            let mut inbetweens = bs
                .authored_attributes_in_namespace("inbetweens")
                .map_err(fail)?;
            inbetweens.sort_by(|a, b| a.name().cmp(b.name()));
            for attr in inbetweens {
                let attr_name = attr.name();
                if attr_name.ends_with(":normalOffsets") {
                    continue;
                }
                let Some(sub) = attr_name.strip_prefix("inbetweens:") else {
                    continue;
                };
                if sub.is_empty() || sub.contains(':') {
                    continue;
                }
                let weight = attr
                    .metadata::<vt::Value>("weight")
                    .map_err(fail)?
                    .as_ref()
                    .and_then(number)
                    .with_context(|| {
                        format!("blend shape {bs_label} inbetween {sub} is missing weight metadata")
                    })?;
                ensure!(
                    weight.is_finite()
                        && weight != 0.
                        && (weight - 1.).abs() > 1e-6
                        && (-limit..=limit).contains(&weight),
                    "blend shape {bs_label} inbetween {sub} has an invalid weight"
                );
                let inb_offsets = self
                    .read(&bs, attr_name)?
                    .as_ref()
                    .and_then(triples)
                    .with_context(|| {
                        format!("blend shape {bs_label} inbetween {sub} is missing offsets")
                    })?;
                ensure!(
                    inb_offsets.len() == expected,
                    "blend shape {bs_label} inbetween {sub} has {} offsets, expected {expected}",
                    inb_offsets.len()
                );
                ensure!(
                    inb_offsets
                        .iter()
                        .all(|v| v.is_finite() && v.abs().max_element() <= 1e10),
                    "blend shape {bs_label} inbetween {sub} has nonfinite offsets"
                );
                let inb_normals = match self.read(&bs, &format!("{attr_name}:normalOffsets"))? {
                    Some(v) => {
                        let list = triples(&v).with_context(|| {
                            format!(
                                "blend shape {bs_label} inbetween {sub} has invalid normalOffsets"
                            )
                        })?;
                        ensure!(
                            list.len() == expected,
                            "blend shape {bs_label} inbetween {sub} has {} normalOffsets, expected {expected}",
                            list.len()
                        );
                        ensure!(
                            list.iter()
                                .all(|n| n.is_finite() && n.abs().max_element() <= 1e6),
                            "blend shape {bs_label} inbetween {sub} has nonfinite normalOffsets"
                        );
                        Some(list)
                    }
                    None => None,
                };
                channel_keys.push(UsdBlendKey {
                    name: format!("{shape_name}:{sub}"),
                    weight,
                    point_indices: point_indices.clone(),
                    offsets: inb_offsets,
                    normal_offsets: inb_normals,
                });
            }
            channel_keys.push(UsdBlendKey {
                name: shape_name.clone(),
                weight: 1.0,
                point_indices,
                offsets,
                normal_offsets,
            });
            channel_keys.sort_by(|a, b| a.weight.total_cmp(&b.weight));
            for pair in channel_keys.windows(2) {
                ensure!(
                    pair[1].weight - pair[0].weight > 1e-6,
                    "blend shape {bs_label} has duplicate inbetween weights"
                );
            }
            let thresholds = channel_keys.iter().map(|k| k.weight).collect();
            channels.push(UsdBlendChannel {
                name: shape_name,
                thresholds,
            });
            keys.extend(channel_keys);
            ensure!(
                keys.len() <= MAX_MORPH_TARGETS,
                "mesh {label} exceeds {MAX_MORPH_TARGETS} blend shape targets"
            );
        }
        Ok((keys, channels))
    }

    /// One `SkelAnimation` as a clip on the joints and/or blend shapes it drives.
    fn clip(
        &mut self,
        source: &mut Source,
        skeleton: Option<&str>,
        path: &sdf::Path,
    ) -> Result<()> {
        let prim = self.prim(path)?;
        let label = Self::label(&prim);
        let rate = Some(self.stage.time_codes_per_second())
            .filter(|rate| rate.is_finite() && *rate > 0.)
            .unwrap_or(24.);
        type Track = Vec<(f64, Vec<[f32; 4]>)>;
        let mut tracks = Vec::<(Path, Track)>::new();
        let mut nodes = Vec::new();
        if let Some(skeleton) = skeleton {
            let joints = self
                .read(&prim, "joints")?
                .as_ref()
                .and_then(tokens)
                .unwrap_or_default();
            ensure!(
                joints.len() <= MAX_NODES,
                "animation {label} has more than {MAX_NODES} joints"
            );
            nodes = {
                let skeleton = &self.skeletons[skeleton];
                joints
                    .iter()
                    .map(|name| skeleton.names.get(name).map(|&j| skeleton.nodes[j]))
                    .collect::<Vec<_>>()
            };
            if nodes.iter().any(Option::is_none) {
                source.warnings.insert(format!(
                    "Animation {label} names joints its skeleton lacks. Those tracks are omitted."
                ));
            }
            for (name, target) in [
                ("translations", Path::Translation),
                ("rotations", Path::Rotation),
                ("scales", Path::Scale),
            ] {
                let attribute = prim.attribute(name);
                let mut samples = attribute.time_samples().map_err(fail)?.unwrap_or_default();
                if samples.is_empty() {
                    match attribute.get::<vt::Value>().map_err(fail)? {
                        Some(value) => samples.push((f64::NAN, value)),
                        None => continue,
                    }
                }
                let mut track = Track::with_capacity(samples.len());
                for (time, value) in &samples {
                    if matches!(value, vt::Value::ValueBlock) {
                        continue;
                    }
                    let values = if target == Path::Rotation {
                        rotations(value)
                            .map(|list| {
                                list.into_iter()
                                    .map(|q| {
                                        let q = Quat::from_array(q);
                                        (q.is_finite() && q.length() > 1e-4)
                                            .then(|| q.normalize().to_array())
                                    })
                                    .collect::<Option<Vec<_>>>()
                                    .with_context(|| {
                                        format!(
                                            "animation {label} has a zero or nonfinite rotation"
                                        )
                                    })
                            })
                            .transpose()?
                    } else {
                        triples(value)
                            .map(|list| list.into_iter().map(|v| v.extend(0.).to_array()).collect())
                    };
                    let values = values
                        .filter(|list: &Vec<[f32; 4]>| list.len() == joints.len())
                        .with_context(|| {
                            format!(
                                "animation {label} has {name} that do not match its {} joints",
                                joints.len()
                            )
                        })?;
                    track.push((*time, values));
                }
                if !track.is_empty() {
                    tracks.push((target, track));
                }
            }
        }
        // Optional animated blend shape weights.
        let anim_shapes = self
            .read(&prim, "blendShapes")?
            .as_ref()
            .and_then(tokens)
            .unwrap_or_default();
        let mut weight_track = Vec::<(f64, Vec<f32>)>::new();
        if !anim_shapes.is_empty() {
            ensure!(
                anim_shapes.len() <= MAX_MORPH_ROWS,
                "animation {label} lists too many blendShapes"
            );
            let attr = prim.attribute("blendShapeWeights");
            let mut samples = attr.time_samples().map_err(fail)?.unwrap_or_default();
            if samples.is_empty() {
                if let Some(value) = attr.get::<vt::Value>().map_err(fail)? {
                    samples.push((f64::NAN, value));
                }
            }
            let limit = world::visual::MORPH_LIMIT;
            for (time, value) in &samples {
                if matches!(value, vt::Value::ValueBlock) {
                    continue;
                }
                let list = floats(value)
                    .filter(|v| v.len() == anim_shapes.len())
                    .with_context(|| {
                        format!(
                            "animation {label} has blendShapeWeights that do not match its {} blendShapes",
                            anim_shapes.len()
                        )
                    })?;
                ensure!(
                    list.iter().all(|w| (-limit..=limit).contains(w)),
                    "animation {label} has an invalid or out-of-range blendShapeWeight"
                );
                weight_track.push((*time, list));
            }
        }
        // Clip time starts at the stage start, or at the first sample.
        let first = tracks
            .iter()
            .filter_map(|(_, track)| track.first().map(|s| s.0).filter(|t| t.is_finite()))
            .chain(
                weight_track
                    .first()
                    .map(|s| s.0)
                    .filter(|t| t.is_finite()),
            )
            .fold(f64::INFINITY, f64::min);
        let origin = if self.stage.has_authored_time_code_range() {
            self.stage.start_time_code()
        } else {
            first
        };
        let origin = if origin.is_finite() { origin } else { 0. };
        let mut clip = Clip {
            name: source.clip_name(prim.path().name().unwrap_or("")),
            length: 0.,
            channels: vec![],
        };
        for (target, track) in &tracks {
            for (j, node) in nodes.iter().enumerate() {
                let Some(node) = *node else { continue };
                let still = track.iter().all(|s| s.1[j] == track[0].1[j]);
                if still {
                    let rest = &source.rig.nodes[node].rest;
                    let rest = match target {
                        Path::Translation => Vec3::from_array(rest.translation).extend(0.),
                        Path::Rotation => art::Vec4::from_array(rest.rotation),
                        _ => Vec3::from_array(rest.scale).extend(0.),
                    };
                    let value = art::Vec4::from_array(track[0].1[j]);
                    if value.abs_diff_eq(rest, 1e-6)
                        || *target == Path::Rotation && value.abs_diff_eq(-rest, 1e-6)
                    {
                        continue;
                    }
                }
                fbx_scene::push_keys(
                    source,
                    &mut clip,
                    node,
                    *target,
                    track
                        .iter()
                        .take(if still { 1 } else { track.len() })
                        .map(|(time, values)| {
                            let time = if time.is_finite() { (time - origin) / rate } else { 0. };
                            (time, values[j])
                        }),
                )?;
            }
        }
        if !weight_track.is_empty() {
            let mut shape_index = BTreeMap::new();
            for (idx, name) in anim_shapes.iter().enumerate() {
                shape_index.entry(name.as_str()).or_insert(idx);
            }
            let mut raw_samples: Vec<(f32, &Vec<f32>)> = Vec::with_capacity(weight_track.len());
            for (tc, vals) in &weight_track {
                let t = if tc.is_finite() {
                    (((tc - origin) / rate) as f32).max(0.)
                } else {
                    0.
                };
                ensure!(
                    t.is_finite() && (0.0..=86_400.).contains(&t),
                    "animation {label} has an invalid blendShapeWeights time"
                );
                if raw_samples.last().is_some_and(|(prev, _)| *prev == t) {
                    raw_samples.pop();
                }
                raw_samples.push((t, vals));
            }
            let eval_raw = |time: f32, slot: usize| -> f64 {
                let i = raw_samples.partition_point(|(t, _)| *t <= time);
                if i == 0 {
                    return raw_samples[0].1[slot] as f64;
                }
                if i >= raw_samples.len() {
                    return raw_samples[raw_samples.len() - 1].1[slot] as f64;
                }
                let (t0, v0) = (raw_samples[i - 1].0, raw_samples[i - 1].1[slot] as f64);
                let (t1, v1) = (raw_samples[i].0, raw_samples[i].1[slot] as f64);
                let dt = (t1 - t0) as f64;
                if dt <= 1e-9 {
                    v1
                } else {
                    v0 + (v1 - v0) * ((time - t0) as f64 / dt).clamp(0., 1.)
                }
            };
            let limit = world::visual::MORPH_LIMIT;
            for blend in &self.blends {
                let matches = blend.animation.as_ref() == Some(path)
                    || (blend.animation.is_none()
                        && skeleton.is_some()
                        && blend.skeleton.as_deref() == skeleton);
                if !matches {
                    continue;
                }
                let Some(rest) = source.rig.morphs.get(&blend.node) else {
                    continue;
                };
                let width = rest.len();
                let mapped: Vec<Option<usize>> = blend
                    .channels
                    .iter()
                    .map(|ch| shape_index.get(ch.name.as_str()).copied())
                    .collect();
                if mapped.iter().all(Option::is_none) {
                    continue;
                }
                let mut times: Vec<f32> = raw_samples.iter().map(|(t, _)| *t).collect();
                let mut crossings = Vec::new();
                for (ch, &slot) in blend.channels.iter().zip(&mapped) {
                    let (Some(slot), true) = (slot, ch.thresholds.len() >= 2) else {
                        continue;
                    };
                    for ab in raw_samples.windows(2) {
                        let (t0, w0) = (ab[0].0, ab[0].1[slot] as f64);
                        let (t1, w1) = (ab[1].0, ab[1].1[slot] as f64);
                        for &k in ch.thresholds.iter().chain(std::iter::once(&0.)) {
                            if w0.min(w1) < k && k < w0.max(w1) {
                                crossings
                                    .push(t0 + (t1 - t0) * ((k - w0) / (w1 - w0)) as f32);
                                ensure!(
                                    crossings.len() <= NATIVE_MAX_KEYS,
                                    "too many progressive USD blend shape crossings"
                                );
                            }
                        }
                    }
                }
                if !crossings.is_empty() {
                    times.extend(crossings);
                    times.sort_by(f32::total_cmp);
                    times.dedup();
                }
                let sample_count = source.weight_budget(blend.node, times.len(), Curve::Linear)?;
                let mut values = vec![0.; sample_count];
                for (&time, row) in times.iter().zip(values.chunks_exact_mut(width)) {
                    let mut offset = 0;
                    for (ch, &slot) in blend.channels.iter().zip(&mapped) {
                        let end = offset + ch.thresholds.len();
                        if let Some(slot) = slot {
                            let w = eval_raw(time, slot);
                            effective_progressive(&ch.thresholds, w, &mut row[offset..end]);
                            ensure!(
                                row[offset..end]
                                    .iter()
                                    .all(|v| (-limit..=limit).contains(v)),
                                "animation {label} produces an out-of-range progressive morph weight"
                            );
                        }
                        offset = end;
                    }
                }
                if values
                    .chunks_exact(width)
                    .all(|r| r.iter().zip(rest).all(|(&v, t)| v == t.weight))
                {
                    continue;
                }
                source.weight_track(&mut clip, blend.node, Curve::Linear, &times, &values)?;
            }
        }
        if !clip.channels.is_empty() {
            source.rig.clips.push(clip);
        }
        Ok(())
    }
}

impl Source {
    pub(super) fn read_usd(&mut self, files: &Files, file: &str, settings: &Value) -> Result<()> {
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(STACK)
                .spawn_scoped(scope, || self.read_stage(files, file, settings))
                .context("the USD reader could not start")?
                .join()
                .map_err(|_| anyhow::anyhow!("the USD reader stopped unexpectedly"))?
        })
    }
    fn read_stage(&mut self, files: &Files, file: &str, settings: &Value) -> Result<()> {
        let stage = open(files, file)?;
        let root = stage.prim(sdf::Path::abs_root()).map_err(fail)?;
        let up = root
            .metadata::<vt::Value>("upAxis")
            .map_err(fail)?
            .as_ref()
            .and_then(text)
            .unwrap_or_else(|| "Y".to_string());
        let turn = match up.as_str() {
            "Y" => Mat4::IDENTITY,
            "Z" => Mat4::from_rotation_x(-art::FRAC_PI_2),
            _ => bail!("the stage upAxis must be Y or Z"),
        };
        // An unauthored stage is in centimetres.
        let unit = root
            .metadata::<vt::Value>("metersPerUnit")
            .map_err(fail)?
            .as_ref()
            .and_then(number)
            .unwrap_or(0.01);
        ensure!(
            (0.000001..=10_000.).contains(&unit),
            "the stage metersPerUnit is out of range"
        );
        self.basis = Some(Mat4::from_scale(Vec3::splat(unit as f32)) * turn);
        let mut scene = Scene {
            stage: &stage,
            files,
            file,
            settings,
            prims: 0,
            meshes: 0,
            items: vec![],
            rigs: vec![],
            skeletons: BTreeMap::new(),
            blends: vec![],
            skins: BTreeMap::new(),
            looks: BTreeMap::new(),
            names: BTreeMap::new(),
            omitted: BTreeSet::new(),
            sampled: false,
            subdivided: false,
            fanned: false,
        };
        scene.walk(self)?;
        let rigs = std::mem::take(&mut scene.rigs);
        for (path, node, _) in &rigs {
            scene.skeleton(self, path, *node)?;
        }
        let items = std::mem::take(&mut scene.items);
        for item in &items {
            scene.mesh(self, item)?;
        }
        // Skeletal & blend-shape animation: one clip per (skeleton, animationSource).
        let mut pairs: Vec<(Option<String>, sdf::Path)> = Vec::new();
        let mut seen_pairs: BTreeSet<(Option<String>, String)> = BTreeSet::new();
        for (path, _, animation) in &rigs {
            if let Some(animation) = animation {
                let prim = scene.prim(animation)?;
                if scene.kind(&prim)? == "SkelAnimation" {
                    let skel = Some(path.as_str().to_string());
                    if seen_pairs.insert((skel.clone(), animation.as_str().to_string())) {
                        pairs.push((skel, animation.clone()));
                    }
                }
            }
        }
        let blend_anims: Vec<(Option<String>, sdf::Path)> = scene
            .blends
            .iter()
            .filter_map(|b| Some((b.skeleton.clone(), b.animation.clone()?)))
            .collect();
        for (skel, animation) in blend_anims {
            let prim = scene.prim(&animation)?;
            if scene.kind(&prim)? == "SkelAnimation"
                && seen_pairs.insert((skel.clone(), animation.as_str().to_string()))
            {
                pairs.push((skel, animation));
            }
        }
        let labels = pairs
            .iter()
            .map(|(_, animation)| animation.name().unwrap_or("").to_string())
            .collect::<Vec<_>>();
        let selected = Source::select_clips(settings, labels.iter().map(String::as_str))?;
        for ((skeleton, animation), chosen) in pairs.iter().zip(selected) {
            if chosen {
                scene.clip(self, skeleton.as_deref(), animation)?;
            }
        }
        // Composition is lazy, so its problems are known only now.
        let problems = stage.composition_errors();
        if let Some(problem) = problems.first() {
            let text = short(&format!("{problem:?}"));
            ensure!(
                !problems
                    .iter()
                    .any(|p| format!("{p:?}").starts_with("UnresolvedLayer")),
                "a USD layer this stage refers to is missing from the archive. Import a USDZ or ZIP that holds every layer. {text}"
            );
            self.warnings.insert(format!(
                "USD composition reported {} problems. The first: {text}",
                problems.len()
            ));
        }
        for kind in &scene.omitted {
            self.warnings
                .insert(format!("{kind} prims are omitted from the USD stage."));
        }
        if scene.sampled {
            self.warnings.insert(
                "Time-sampled attributes other than skeleton animation use their earliest sample."
                    .to_string(),
            );
        }
        if scene.subdivided {
            self.warnings.insert(
                "Subdivision surfaces import as their control mesh. Set subdivisionScheme to none or subdivide before export.".to_string(),
            );
        }
        if scene.fanned {
            self.warnings.insert(format!(
                "Faces above {} corners use fan triangulation. Triangulate concave polygons before export.",
                obj_scene::MAX_EAR_CORNERS
            ));
        }
        Ok(())
    }
}
