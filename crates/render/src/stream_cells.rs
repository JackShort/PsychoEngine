//! Core data structures, SHA-256 verification, procedural & cached mesh
//! geometry, HLOD distance cross-fade, rebase-invariant coordinates, and
//! deterministic vegetation placement for streamed worlds (`cells.stream`).
use glam::{Mat3, Quat, Vec3};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) type C3 = [i32; 3];

/// Matches `crates/engine/src/levels/stream.rs`: worlds above this cell count
/// automatically use paged manifests and per-page cell bundles.
pub(crate) const PAGED_MANIFEST_THRESHOLD: u64 = 4096;

/// Exact power-of-two period (in metres) used for rebase-invariant procedural
/// terrain noise and vegetation wind phase. Every shader octave period divides
/// this constant so floating-origin shifts preserve bit-exact surface detail.
pub(crate) const WORLD_PERIOD_M: i64 = 1024;

/// Default bounded GPU/CPU budget for cached streamed asset meshes (128 MiB).
pub(crate) const DEFAULT_ASSET_CACHE_BYTES: usize = 128 * 1024 * 1024;

/// Upper budget on GPU-instanced streamed vegetation tufts per frame (clamped at
/// runtime against `device.limits().max_buffer_size / size_of::<GpuInstance>()`).
pub(crate) const MAX_VEGETATION_INSTANCES: usize = 262_144;

/// Compute the runtime vegetation tuft budget bounded by both
/// `MAX_VEGETATION_INSTANCES` and the adapter's maximum vertex buffer size.
pub(crate) fn vegetation_budget(max_buffer_size: u64) -> usize {
    let gpu_cap = (max_buffer_size / std::mem::size_of::<GpuInstance>() as u64)
        .min(usize::MAX as u64) as usize;
    MAX_VEGETATION_INSTANCES.min(gpu_cap)
}

/// Number of built-in procedural unit shapes.
pub(crate) const BUILTIN_SHAPES: usize = 7;

/// Surface mode encoded in `GpuInstance.centre_mode[3]`.
pub(crate) const MODE_VISUAL: f32 = 0.0;
pub(crate) const MODE_HLOD: f32 = 1.0;
pub(crate) const MODE_VEGETATION: f32 = 2.0;

/// Built-in procedural unit geometry kinds (normalized to `[-1, 1]^3`, except
/// `GrassTuft` which is rooted at `y = 0..1`).
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum ShapeKind {
    Box = 0,
    Sphere = 1,
    Cylinder = 2,
    Capsule = 3,
    Cone = 4,
    Plane = 5,
    GrassTuft = 6,
}

impl ShapeKind {
    pub(crate) fn from_kind_str(kind: &str) -> Self {
        match kind {
            "sphere" | "ellipsoid" | "ball" | "orb" => Self::Sphere,
            "cylinder" | "pillar" | "column" | "tube" | "barrel" | "torus" => Self::Cylinder,
            "capsule" | "pill" | "character" => Self::Capsule,
            "cone" | "canopy" | "tree" | "pine" | "pyramid" | "roof" => Self::Cone,
            "plane" | "slab" | "quad" | "floor" | "platform" | "deck" => Self::Plane,
            _ => Self::Box,
        }
    }

    pub(crate) fn from_legacy_proxy_code(code: f32) -> Self {
        match code.round() as i32 {
            1 => Self::Sphere,
            2 => Self::Cylinder,
            3 => Self::Capsule,
            4 => Self::Cone,
            5 => Self::Plane,
            _ => Self::Box,
        }
    }

    pub(crate) fn index(self) -> usize {
        self as usize
    }
}

/// GPU per-instance attribute record (`64` bytes, 4 × `vec4f`).
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct GpuInstance {
    /// `xyz` = frame-space centre (or root base for grass), `w` = surface mode (`0` visual, `1` HLOD, `2` vegetation).
    pub centre_mode: [f32; 4],
    /// Unit quaternion `(x, y, z, w)`.
    pub rot: [f32; 4],
    /// `xyz` = half extents (or tuft scale), `w` = exact 24-bit sRGB integer.
    pub half_color: [f32; 4],
    /// `x` = roughness, `y` = metallic, `z` = emission, `w` = signed opacity/cross-fade coverage.
    pub material: [f32; 4],
}

/// Draw target key for batching instanced meshes in `Field`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum MeshBatchKey {
    Builtin(u32),
    Asset(String),
}

// ---------------------------------------------------------------------------
// Streamed JSON schemas (inline & paged manifests, bundles, pages, packs, meshes)
// ---------------------------------------------------------------------------

#[allow(dead_code)]
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageHlod {
    #[serde(default)]
    pub bounds_min: [f32; 3],
    #[serde(default)]
    pub bounds_max: [f32; 3],
    #[serde(default)]
    pub radius: f32,
    #[serde(default)]
    pub static_visuals: u32,
    #[serde(default)]
    pub model_visuals: u32,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct PageCell {
    pub cell: C3,
    #[serde(default)]
    pub proxies: Vec<f32>,
    #[serde(default)]
    pub hlod: Option<PageHlod>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Page {
    pub page: [i32; 2],
    pub y: i32,
    pub size: u32,
    pub segments: i64,
    pub stride: i64,
    pub side: i64,
    pub origin: [i64; 2],
    pub heights: Vec<i16>,
    pub colors: Vec<u32>,
    pub cells: Vec<PageCell>,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VisualRef {
    #[serde(default)]
    pub entity: String,
    #[serde(default)]
    pub actor: Option<String>,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub asset: Option<String>,
    #[serde(default)]
    pub asset_digest: Option<String>,
    #[serde(default)]
    pub material: Option<String>,
    #[serde(default)]
    pub material_digest: Option<String>,
    #[serde(default)]
    pub translation: [f32; 3],
    #[serde(default = "default_quat")]
    pub rotation: [f32; 4],
    #[serde(default = "default_scale")]
    pub scale: [f32; 3],
    #[serde(default = "default_half")]
    pub bounds_half: [f32; 3],
    #[serde(default = "default_color")]
    pub color: String,
    #[serde(default = "default_roughness")]
    pub roughness: f32,
    #[serde(default)]
    pub metallic: f32,
    #[serde(default)]
    pub emission: f32,
    #[serde(default = "default_one")]
    pub opacity: f32,
    #[serde(default = "default_true")]
    pub casts_shadow: bool,
    #[serde(default = "default_mask")]
    pub section_mask: u32,
    #[serde(default)]
    pub clip: Option<String>,
    #[serde(default = "default_true")]
    pub static_placement: bool,
    #[serde(default)]
    pub lod_radius: f32,
}

fn default_quat() -> [f32; 4] { [0.0, 0.0, 0.0, 1.0] }
fn default_scale() -> [f32; 3] { [1.0, 1.0, 1.0] }
fn default_half() -> [f32; 3] { [0.5, 0.5, 0.5] }
fn default_color() -> String { "#9aa0a6".into() }
fn default_roughness() -> f32 { 0.72 }
fn default_one() -> f32 { 1.0 }
fn default_true() -> bool { true }
fn default_mask() -> u32 { u32::MAX }

#[allow(dead_code)]
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AssetRef {
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub digest: String,
    #[serde(default)]
    pub instances: u32,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HlodCluster {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub bounds_min: [f32; 3],
    #[serde(default)]
    pub bounds_max: [f32; 3],
    #[serde(default)]
    pub center: [f32; 3],
    #[serde(default)]
    pub radius: f32,
    #[serde(default)]
    pub visual_count: u32,
    #[serde(default)]
    pub model_count: u32,
    #[serde(default)]
    pub assets: Vec<String>,
    #[serde(default)]
    pub dominant_color: String,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HlodSummary {
    #[serde(default)]
    pub bounds_min: [f32; 3],
    #[serde(default)]
    pub bounds_max: [f32; 3],
    #[serde(default)]
    pub radius: f32,
    #[serde(default)]
    pub static_visuals: u32,
    #[serde(default)]
    pub dynamic_visuals: u32,
    #[serde(default)]
    pub model_visuals: u32,
    #[serde(default)]
    pub clusters: Vec<HlodCluster>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AssetMeshData {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub digest: String,
    #[serde(default)]
    pub vertices: Vec<[f32; 6]>,
    #[serde(default)]
    pub positions: Vec<f32>,
    #[serde(default)]
    pub normals: Vec<f32>,
    #[serde(default)]
    pub indices: Vec<u32>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Pack {
    pub cell: C3,
    pub segments: i64,
    pub heights: Vec<i16>,
    #[serde(default)]
    pub proxies: Vec<f32>,
    #[serde(default)]
    pub actors: Vec<String>,
    #[serde(default)]
    pub roots: BTreeMap<String, [f32; 7]>,
    #[serde(default)]
    pub visuals: Vec<VisualRef>,
    #[serde(default)]
    pub assets: BTreeMap<String, AssetRef>,
    #[serde(default)]
    pub hlod: Option<HlodSummary>,
    #[serde(default)]
    pub asset_meshes: BTreeMap<String, AssetMeshData>,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct ManifestFileMeta {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct ManifestCellMeta {
    pub cell: C3,
    #[serde(default)]
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub entities: u64,
    #[serde(default)]
    pub models: u64,
    #[serde(default)]
    pub assets: Vec<String>,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageManifest {
    pub version: u32,
    pub mode: String,
    pub page: [i32; 2],
    pub y: i32,
    pub name: String,
    pub page_file: ManifestFileMeta,
    #[serde(default)]
    pub bundle: Option<ManifestFileMeta>,
    #[serde(default)]
    pub cell_count: u64,
    pub cells: BTreeMap<String, ManifestCellMeta>,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct CellBundleHeader {
    pub version: u32,
    pub page: [i32; 2],
    pub y: i32,
    pub name: String,
    #[serde(default)]
    pub partial: bool,
    // Ignore values but have serde reject repeated top-level cells keys.
    #[serde(default)]
    pub cells: Option<serde::de::IgnoredAny>,
}

// ---------------------------------------------------------------------------
// Pure-Rust FIPS 180-4 SHA-256 (zero external crate dependencies)
// ---------------------------------------------------------------------------

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// Compute lowercase hex SHA-256 digest of `data`.
pub(crate) fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).next_multiple_of(64));
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 64];
    for chunk in padded.chunks_exact(64) {
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = String::with_capacity(64);
    for word in h {
        use std::fmt::Write;
        let _ = write!(out, "{word:08x}");
    }
    out
}

/// Extract exact raw UTF-8 byte ranges for every direct member of a named object
/// field (e.g. `"cells"`) in a top-level JSON object. Preserves exact byte slices
/// so per-cell SHA-256 digests match the exporter's `serde_json::to_vec` bytes.
pub(crate) fn extract_json_object_slices(bytes: &[u8], target_key: &str) -> Option<BTreeMap<String, (usize, usize)>> {
    let skip_ws = |mut i: usize| -> usize {
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        }
        i
    };
    let read_string = |start: usize| -> Option<(String, usize)> {
        if bytes.get(start) != Some(&b'"') {
            return None;
        }
        let mut i = start + 1;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' => i += 2,
                b'"' => {
                    let s: String = serde_json::from_slice(&bytes[start..=i]).ok()?;
                    return Some((s, i + 1));
                }
                _ => i += 1,
            }
        }
        None
    };
    let skip_value = |start: usize| -> Option<usize> {
        let mut i = skip_ws(start);
        match *bytes.get(i)? {
            b'{' | b'[' => {
                let mut depth = 0usize;
                let mut in_str = false;
                while i < bytes.len() {
                    let b = bytes[i];
                    if in_str {
                        if b == b'\\' {
                            i += 2;
                            continue;
                        }
                        if b == b'"' {
                            in_str = false;
                        }
                    } else {
                        match b {
                            b'"' => in_str = true,
                            b'{' | b'[' => depth += 1,
                            b'}' | b']' => {
                                depth = depth.checked_sub(1)?;
                                if depth == 0 {
                                    return Some(i + 1);
                                }
                            }
                            _ => {}
                        }
                    }
                    i += 1;
                }
                None
            }
            b'"' => {
                let (_, end) = read_string(i)?;
                Some(end)
            }
            _ => {
                while i < bytes.len() && !matches!(bytes[i], b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n') {
                    i += 1;
                }
                Some(i)
            }
        }
    };

    let mut i = skip_ws(0);
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    i = skip_ws(i + 1);
    while i < bytes.len() && bytes[i] != b'}' {
        let (key, next) = read_string(i)?;
        i = skip_ws(next);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws(i + 1);
        if key == target_key {
            if bytes.get(i) != Some(&b'{') {
                return None;
            }
            i = skip_ws(i + 1);
            let mut out = BTreeMap::new();
            while i < bytes.len() && bytes[i] != b'}' {
                let (ckey, cnext) = read_string(i)?;
                i = skip_ws(cnext);
                if bytes.get(i) != Some(&b':') {
                    return None;
                }
                let val_start = skip_ws(i + 1);
                let val_end = skip_value(val_start)?;
                // A repeated name is ambiguous even if the outer file is pinned.
                if out.insert(ckey, (val_start, val_end)).is_some() { return None; }
                i = skip_ws(val_end);
                if bytes.get(i) == Some(&b',') {
                    i = skip_ws(i + 1);
                } else {
                    break;
                }
            }
            return Some(out);
        }
        i = skip_ws(skip_value(i)?);
        if bytes.get(i) == Some(&b',') {
            i = skip_ws(i + 1);
        } else {
            break;
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Naming, colour & rebase-invariant coordinate helpers
// ---------------------------------------------------------------------------

pub(crate) fn cell_key(c: C3) -> String {
    format!("c{}_{}_{}", c[0], c[1], c[2])
}

pub(crate) fn page_of(c: C3) -> ([i32; 2], i32) {
    ([c[0].div_euclid(16), c[2].div_euclid(16)], c[1])
}

pub(crate) fn page_name(p: [i32; 2], y: i32) -> String {
    format!("p{}_{}_{}", p[0], y, p[1])
}

pub(crate) fn parse_hex_rgb(hex: &str) -> u32 {
    let s = hex.trim().trim_start_matches('#');
    if s.len() == 6 {
        u32::from_str_radix(s, 16).unwrap_or(0x8c9298) & 0xff_ffff
    } else if s.len() == 3 {
        let mut out = 0u32;
        for ch in s.chars() {
            let nib = ch.to_digit(16).unwrap_or(8);
            out = (out << 8) | (nib << 4) | nib;
        }
        out & 0xff_ffff
    } else {
        0x8c9298
    }
}

pub(crate) fn safe_quat(q: [f32; 4]) -> Quat {
    let v = Quat::from_xyzw(q[0], q[1], q[2], q[3]);
    if v.is_finite() && v.length_squared() > 1e-8 {
        v.normalize()
    } else {
        Quat::IDENTITY
    }
}

/// Rebase-invariant wrapped phase `(origin * size) mod WORLD_PERIOD_M`.
/// Adding this to any frame-space coordinate produces world coordinates whose
/// periodic noise evaluations are identical across arbitrary floating-origin
/// rebases, while keeping `f32` magnitudes bounded under `~2048` m.
pub(crate) fn world_phase(origin: C3, size: u32) -> [f32; 3] {
    let sz = i64::from(size);
    [
        (i64::from(origin[0]) * sz).rem_euclid(WORLD_PERIOD_M) as f32,
        (i64::from(origin[1]) * sz).rem_euclid(WORLD_PERIOD_M) as f32,
        (i64::from(origin[2]) * sz).rem_euclid(WORLD_PERIOD_M) as f32,
    ]
}

/// CPU mirror of `far_field.wgsl`'s periodic value noise (used in tests to
/// verify bit-exact rebase invariance across floating-origin shifts).
#[cfg(test)]
pub(crate) fn periodic_noise_2d(wx: f32, wz: f32, cell_m: f32, per_cells: i32) -> f32 {
    let hash2p = |ix: i32, iz: i32, per: i32| -> f32 {
        let mask = per - 1;
        let ux = (ix & mask) as u32;
        let uz = (iz & mask) as u32;
        let mut h = ux
            .wrapping_mul(374761393)
            .wrapping_add(uz.wrapping_mul(668265263))
            .wrapping_add((per as u32).wrapping_mul(1442695041));
        h = (h ^ (h >> 13)).wrapping_mul(1274126177);
        h ^= h >> 16;
        (h & 0x00ff_ffff) as f32 * (1.0 / 16777216.0)
    };
    let qx = wx / cell_m;
    let qz = wz / cell_m;
    let fx = qx.floor();
    let fz = qz.floor();
    let tx = qx - fx;
    let tz = qz - fz;
    let sx = tx * tx * (3.0 - 2.0 * tx);
    let sz = tz * tz * (3.0 - 2.0 * tz);
    let ix = fx as i32;
    let iz = fz as i32;
    let a = hash2p(ix, iz, per_cells);
    let b = hash2p(ix + 1, iz, per_cells);
    let c = hash2p(ix, iz + 1, per_cells);
    let d = hash2p(ix + 1, iz + 1, per_cells);
    let ab = a + (b - a) * sx;
    let cd = c + (d - c) * sx;
    ab + (cd - ab) * sz
}

// ---------------------------------------------------------------------------
// HLOD distance-band cross-fade math
// ---------------------------------------------------------------------------

#[inline]
pub(crate) fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-4)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Cross-fade weights `(detail_fade, hlod_fade, standin_fade)` at Euclidean
/// distance `dist` (metres) for a cell with `has_hlod_clusters`.
///
/// Guarantees:
/// - Inside `[0, hlod_start]`: `(1, 0, 0)` (pure full-detail visuals).
/// - Across `[hlod_start, hlod_full]`: `detail_fade + hlod_fade == 1.0`
///   (exact complementary Bayer screen-door cross-fade!).
/// - Across `[hlod_full, hlod_end]`: `(0, 1, 0)` (pure HLOD quadrant clusters).
/// - Across `[hlod_end, hlod_fade_out]`: `hlod_fade + standin_fade == 1.0`
///   (smooth hand-off into far page stand-ins).
/// - Beyond `hlod_fade_out`: `(0, 0, 1)` (far stand-ins).
pub(crate) fn lod_crossfade_weights(
    dist: f32,
    size: f32,
    load_dist: f32,
    release_dist: f32,
    far_dist: f32,
    has_hlod_clusters: bool,
) -> (f32, f32, f32) {
    if !has_hlod_clusters {
        return (1.0, 0.0, 0.0);
    }
    let hlod_start = (load_dist * 0.85).max(size * 0.75);
    let hlod_full = release_dist.max(hlod_start + size * 0.25);
    let hlod_end = (hlod_full + size * 2.5).min(far_dist.max(hlod_full + size * 0.5));
    let hlod_fade_out = hlod_end + size * 0.75;

    if dist <= hlod_start {
        (1.0, 0.0, 0.0)
    } else if dist < hlod_full {
        let t = smoothstep(hlod_start, hlod_full, dist);
        (1.0 - t, t, 0.0)
    } else if dist <= hlod_end {
        (0.0, 1.0, 0.0)
    } else if dist < hlod_fade_out {
        let t = smoothstep(hlod_end, hlod_fade_out, dist);
        (0.0, 1.0 - t, t)
    } else {
        (0.0, 0.0, 1.0)
    }
}

/// Convert an HLOD quadrant cluster (in cell-local coordinates) into a
/// `GpuInstance` with signed complementary cross-fade coverage.
pub(crate) fn hlod_cluster_instance(
    cluster: &HlodCluster,
    offset: Vec3,
    fade: f32,
    complementary_dither: bool,
) -> Option<GpuInstance> {
    if fade <= 0.001 {
        return None;
    }
    let bmin = Vec3::from_array(cluster.bounds_min);
    let bmax = Vec3::from_array(cluster.bounds_max);
    let half = ((bmax - bmin) * 0.5).max(Vec3::splat(0.15));
    if !half.is_finite() || half.length_squared() < 1e-5 {
        return None;
    }
    let center = (bmin + bmax) * 0.5 + offset;
    let color = parse_hex_rgb(&cluster.dominant_color);
    let signed_fade = if complementary_dither { -fade } else { fade };
    Some(GpuInstance {
        centre_mode: [center.x, center.y, center.z, MODE_HLOD],
        rot: [0.0, 0.0, 0.0, 1.0],
        half_color: [half.x, half.y, half.z, color as f32],
        material: [0.80, 0.0, 0.0, signed_fade],
    })
}

/// Convert a structured `VisualRef` into `(MeshBatchKey, GpuInstance)` with
/// optional live root pose interpolation and cross-fade coverage.
pub(crate) fn visual_instance(
    v: &VisualRef,
    offset: Vec3,
    pose: Option<(Vec3, Quat, Vec3, Quat)>,
    fade: f32,
    asset_cache: &AssetMeshCache,
) -> Option<(MeshBatchKey, GpuInstance)> {
    let opacity = (v.opacity.clamp(0.0, 1.0) * fade.clamp(0.0, 1.0)).clamp(0.0, 1.0);
    if opacity <= 0.001 {
        return None;
    }
    let mut at = Vec3::from_array(v.translation);
    let mut q = safe_quat(v.rotation);
    if let Some((authored, inverse, live, rotation)) = pose {
        at = live + rotation * (inverse * (at - authored));
        q = (rotation * inverse * q).normalize();
    } else {
        at += offset;
    }
    let half = Vec3::from_array(v.bounds_half).abs().max(Vec3::splat(0.02));
    let color = parse_hex_rgb(&v.color);
    let key = if let Some(asset_id) = v.asset.as_deref()
        && asset_cache.contains(asset_id)
    {
        MeshBatchKey::Asset(asset_id.to_string())
    } else if v.asset.is_some() || v.kind == "model" {
        // Fallback silhouette heuristic when a referenced model mesh has not arrived yet.
        let shape = if half.y > half.x.max(half.z) * 1.9 {
            ShapeKind::Cylinder
        } else if half.y < half.x.min(half.z) * 0.22 {
            ShapeKind::Plane
        } else {
            ShapeKind::Box
        };
        MeshBatchKey::Builtin(shape as u32)
    } else {
        MeshBatchKey::Builtin(ShapeKind::from_kind_str(&v.kind) as u32)
    };
    Some((
        key,
        GpuInstance {
            centre_mode: [at.x, at.y, at.z, MODE_VISUAL],
            rot: [q.x, q.y, q.z, q.w],
            half_color: [half.x, half.y, half.z, color as f32],
            material: [
                v.roughness.clamp(0.05, 1.0),
                v.metallic.clamp(0.0, 1.0),
                v.emission.clamp(0.0, 16.0),
                opacity,
            ],
        },
    ))
}

/// Convert a legacy 12-float proxy row into `(MeshBatchKey, GpuInstance)`.
pub(crate) fn legacy_proxy_instance(
    row: &[f32],
    offset: Vec3,
    pose: Option<(Vec3, Quat, Vec3, Quat)>,
    fade: f32,
) -> Option<(MeshBatchKey, GpuInstance)> {
    if row.len() < 12 || fade <= 0.001 {
        return None;
    }
    let mut at = Vec3::new(row[1], row[2], row[3]);
    let mut q = safe_quat([row[7], row[8], row[9], row[10]]);
    if let Some((authored, inverse, live, rotation)) = pose {
        at = live + rotation * (inverse * (at - authored));
        q = (rotation * inverse * q).normalize();
    } else {
        at += offset;
    }
    let shape = ShapeKind::from_legacy_proxy_code(row[0]);
    Some((
        MeshBatchKey::Builtin(shape as u32),
        GpuInstance {
            centre_mode: [at.x, at.y, at.z, MODE_VISUAL],
            rot: [q.x, q.y, q.z, q.w],
            half_color: [row[4].abs().max(0.02), row[5].abs().max(0.02), row[6].abs().max(0.02), row[11]],
            material: [0.74, 0.0, 0.0, fade.clamp(0.0, 1.0)],
        },
    ))
}

// ---------------------------------------------------------------------------
// Bounded Streamed Asset Mesh Cache with LRU Eviction
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub(crate) struct CachedAssetMesh {
    pub digest: String,
    pub vertices: Vec<[f32; 6]>,
    pub indices: Vec<u32>,
    pub bytes: usize,
    pub last_used: u64,
    pub revision: u64,
    pub cells: BTreeSet<C3>,
}

pub(crate) struct AssetMeshCache {
    entries: BTreeMap<String, CachedAssetMesh>,
    total_bytes: usize,
    max_bytes: usize,
    clock: u64,
    next_revision: u64,
}

impl Default for AssetMeshCache {
    fn default() -> Self {
        Self::new(DEFAULT_ASSET_CACHE_BYTES)
    }
}

impl AssetMeshCache {
    pub(crate) fn new(max_bytes: usize) -> Self {
        Self {
            entries: BTreeMap::new(),
            total_bytes: 0,
            max_bytes,
            clock: 0,
            next_revision: 1,
        }
    }

    pub(crate) fn bytes(&self) -> usize {
        self.total_bytes
    }

    #[cfg(test)]
    pub(crate) fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn contains(&self, id: &str) -> bool {
        self.entries.contains_key(id)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&String, &CachedAssetMesh)> {
        self.entries.iter()
    }

    pub(crate) fn touch(&mut self, id: &str) {
        self.clock += 1;
        if let Some(entry) = self.entries.get_mut(id) {
            entry.last_used = self.clock;
        }
    }

    pub(crate) fn attach_cell(&mut self, id: &str, cell: C3) {
        self.clock += 1;
        if let Some(entry) = self.entries.get_mut(id) {
            entry.last_used = self.clock;
            entry.cells.insert(cell);
        }
    }

    /// Normalize and insert an imported asset mesh into the bounded cache,
    /// evicting least-recently-used entries when needed to respect `max_bytes`.
    pub(crate) fn insert(
        &mut self,
        id: String,
        digest: String,
        mut vertices: Vec<[f32; 6]>,
        indices: Vec<u32>,
        owner_cell: Option<C3>,
    ) -> Result<bool, String> {
        if id.is_empty() {
            return Err("asset mesh missing id".into());
        }
        if vertices.is_empty() || indices.is_empty() || indices.len() % 3 != 0 {
            return Err(format!("asset mesh {id} has empty or malformed geometry"));
        }
        let vcount = vertices.len() as u32;
        if indices.iter().any(|&idx| idx >= vcount) {
            return Err(format!("asset mesh {id} index out of bounds"));
        }
        let mut bmin = Vec3::splat(f32::INFINITY);
        let mut bmax = Vec3::splat(f32::NEG_INFINITY);
        for v in &vertices {
            if !v.iter().all(|f| f.is_finite()) {
                return Err(format!("asset mesh {id} contains non-finite vertex data"));
            }
            let p = Vec3::new(v[0], v[1], v[2]);
            bmin = bmin.min(p);
            bmax = bmax.max(p);
        }
        // Normalize vertices into [-1, 1]^3 so VisualRef.bounds_half scales them cleanly.
        let center = (bmin + bmax) * 0.5;
        let extent = ((bmax - bmin) * 0.5).max(Vec3::splat(1e-4));
        for v in &mut vertices {
            v[0] = (v[0] - center.x) / extent.x;
            v[1] = (v[1] - center.y) / extent.y;
            v[2] = (v[2] - center.z) / extent.z;
            let n = Vec3::new(v[3], v[4], v[5]).normalize_or(Vec3::Y);
            v[3] = n.x;
            v[4] = n.y;
            v[5] = n.z;
        }
        let bytes = vertices.len() * 24 + indices.len() * 4;
        if bytes > self.max_bytes {
            return Err(format!("asset mesh {id} ({bytes} B) exceeds cache budget ({})", self.max_bytes));
        }

        // If the same id + digest is already cached, just refresh LRU and attach cell.
        if let Some(existing) = self.entries.get_mut(&id)
            && !digest.is_empty()
            && existing.digest == digest
        {
            self.clock += 1;
            existing.last_used = self.clock;
            if let Some(c) = owner_cell {
                existing.cells.insert(c);
            }
            return Ok(false);
        }

        if let Some(old) = self.entries.remove(&id) {
            self.total_bytes = self.total_bytes.saturating_sub(old.bytes);
        }
        while self.total_bytes + bytes > self.max_bytes {
            let victim = self
                .entries
                .iter()
                .min_by_key(|(_, e)| (!e.cells.is_empty(), e.last_used))
                .map(|(k, _)| k.clone());
            let Some(k) = victim else { break };
            if let Some(removed) = self.entries.remove(&k) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
            }
        }
        self.clock += 1;
        let rev = self.next_revision;
        self.next_revision += 1;
        let mut cells = BTreeSet::new();
        if let Some(c) = owner_cell {
            cells.insert(c);
        }
        self.total_bytes += bytes;
        self.entries.insert(
            id,
            CachedAssetMesh {
                digest,
                vertices,
                indices,
                bytes,
                last_used: self.clock,
                revision: rev,
                cells,
            },
        );
        Ok(true)
    }

    pub(crate) fn insert_payload(
        &mut self,
        fallback_id: Option<&str>,
        data: &AssetMeshData,
        owner_cell: Option<C3>,
    ) -> Result<bool, String> {
        let id = if !data.id.is_empty() {
            data.id.clone()
        } else {
            fallback_id.unwrap_or_default().to_string()
        };
        let vertices = if !data.vertices.is_empty() {
            data.vertices.clone()
        } else if !data.positions.is_empty() && data.positions.len() % 3 == 0 {
            let count = data.positions.len() / 3;
            let has_normals = data.normals.len() == data.positions.len();
            let mut out = Vec::with_capacity(count);
            for i in 0..count {
                let p = [
                    data.positions[i * 3],
                    data.positions[i * 3 + 1],
                    data.positions[i * 3 + 2],
                ];
                let n = if has_normals {
                    [data.normals[i * 3], data.normals[i * 3 + 1], data.normals[i * 3 + 2]]
                } else {
                    [0.0, 1.0, 0.0]
                };
                out.push([p[0], p[1], p[2], n[0], n[1], n[2]]);
            }
            out
        } else {
            return Err(format!("asset mesh {id} has no vertices"));
        };
        self.insert(id, data.digest.clone(), vertices, data.indices.clone(), owner_cell)
    }

    /// Release cell references when cells leave the active set, evicting meshes
    /// that are no longer referenced by any resident cell.
    pub(crate) fn retain_cells(&mut self, live_packs: &BTreeSet<C3>) -> Vec<String> {
        let mut evicted = Vec::new();
        for (id, entry) in &mut self.entries {
            if !entry.cells.is_empty() {
                entry.cells.retain(|c| live_packs.contains(c));
                if entry.cells.is_empty() {
                    evicted.push(id.clone());
                }
            }
        }
        for id in &evicted {
            if let Some(removed) = self.entries.remove(id) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
            }
        }
        evicted
    }
}

// ---------------------------------------------------------------------------
// Deterministic Streamed Vegetation Placement
// ---------------------------------------------------------------------------

fn hash_u64(mut x: u64) -> u64 {
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58476d1ce4e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}

fn veg_seed(cell: C3, ix: u32, iz: u32) -> u64 {
    let a = (cell[0] as i64 as u64).wrapping_mul(0x9e3779b185ebca87);
    let b = (cell[1] as i64 as u64).wrapping_mul(0xc2b2ae3d27d4eb4f);
    let c = (cell[2] as i64 as u64).wrapping_mul(0x165667b19e3779f9);
    let d = (u64::from(ix) << 32) | u64::from(iz);
    hash_u64(a ^ b.rotate_left(17) ^ c.rotate_left(33) ^ d.wrapping_mul(0x27d4eb2f165667c5))
}

fn rand01(h: u64) -> f32 {
    ((h >> 40) as u32) as f32 * (1.0 / 16_777_216.0)
}

/// Bilinear height and normal sample inside a cell's height grid (`(n+1) x (n+1)`).
pub(crate) fn sample_pack_ground(pack: &Pack, size: f32, lx: f32, lz: f32) -> (f32, Vec3) {
    let n = pack.segments.max(1) as usize;
    let w = n + 1;
    if pack.heights.len() < w * w {
        return (0.0, Vec3::Y);
    }
    let u = ((lx / size) + 0.5).clamp(0.0, 0.9999) * n as f32;
    let v = ((lz / size) + 0.5).clamp(0.0, 0.9999) * n as f32;
    let i0 = (u.floor() as usize).min(n - 1);
    let j0 = (v.floor() as usize).min(n - 1);
    let fx = u - i0 as f32;
    let fz = v - j0 as f32;
    let h = |i: usize, j: usize| f32::from(pack.heights[j * w + i]) * 0.01;
    let h00 = h(i0, j0);
    let h10 = h(i0 + 1, j0);
    let h01 = h(i0, j0 + 1);
    let h11 = h(i0 + 1, j0 + 1);
    let y = (h00 * (1.0 - fx) + h10 * fx) * (1.0 - fz) + (h01 * (1.0 - fx) + h11 * fx) * fz;
    let step = size / n as f32;
    let dhdx = ((h10 - h00) * (1.0 - fz) + (h11 - h01) * fz) / step.max(1e-3);
    let dhdz = ((h01 - h00) * (1.0 - fx) + (h11 - h10) * fx) / step.max(1e-3);
    let normal = Vec3::new(-dhdx, 1.0, -dhdz).normalize_or(Vec3::Y);
    (y, normal)
}

/// Static obstacle XZ footprint in cell-local space used to clear vegetation.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Footprint {
    pub min_x: f32,
    pub max_x: f32,
    pub min_z: f32,
    pub max_z: f32,
    pub min_y: f32,
}

impl Footprint {
    pub(crate) fn from_pack(pack: &Pack) -> Vec<Self> {
        let mut out = Vec::new();
        if !pack.visuals.is_empty() {
            for v in &pack.visuals {
                if !v.static_placement {
                    continue;
                }
                let q = safe_quat(v.rotation);
                let m = Mat3::from_quat(q);
                let half = Vec3::from_array(v.bounds_half).abs();
                let rx = m.x_axis.x.abs() * half.x + m.y_axis.x.abs() * half.y + m.z_axis.x.abs() * half.z;
                let ry = m.x_axis.y.abs() * half.x + m.y_axis.y.abs() * half.y + m.z_axis.y.abs() * half.z;
                let rz = m.x_axis.z.abs() * half.x + m.y_axis.z.abs() * half.y + m.z_axis.z.abs() * half.z;
                out.push(Self {
                    min_x: v.translation[0] - rx - 0.35,
                    max_x: v.translation[0] + rx + 0.35,
                    min_z: v.translation[2] - rz - 0.35,
                    max_z: v.translation[2] + rz + 0.35,
                    min_y: v.translation[1] - ry,
                });
            }
        } else {
            for (row, id) in pack.proxies.chunks(12).zip(&pack.actors) {
                if row.len() < 12 || !id.is_empty() {
                    continue;
                }
                let rx = row[4].abs() + 0.35;
                let rz = row[6].abs() + 0.35;
                out.push(Self {
                    min_x: row[1] - rx,
                    max_x: row[1] + rx,
                    min_z: row[3] - rz,
                    max_z: row[3] + rz,
                    min_y: row[2] - row[5].abs(),
                });
            }
        }
        out
    }

    fn blocks(&self, x: f32, y: f32, z: f32) -> bool {
        x >= self.min_x && x <= self.max_x && z >= self.min_z && z <= self.max_z && self.min_y <= y + 1.4
    }
}

/// Deterministically generate GPU-instanced vegetation tufts on one live cell.
/// Placement is a pure hash of `(pack.cell, ix, iz)` and never depends on
/// floating-origin or arrival order.
#[allow(clippy::too_many_arguments)]
pub(crate) fn generate_cell_vegetation(
    pack: &Pack,
    page: Option<&Page>,
    size: f32,
    offset: Vec3,
    eye: Vec3,
    max_dist: f32,
    budget: usize,
    out: &mut Vec<GpuInstance>,
) {
    if budget == 0 || out.len() >= budget {
        return;
    }
    let cell_dist = (offset - eye).length();
    if cell_dist > max_dist + size * 0.85 {
        return;
    }
    const GRID: u32 = 12;
    let fade_start = max_dist * 0.62;
    let footprints = Footprint::from_pack(pack);
    let half_s = size * 0.5;
    let slot = size / GRID as f32;

    for iz in 0..GRID {
        for ix in 0..GRID {
            if out.len() >= budget {
                return;
            }
            let h0 = veg_seed(pack.cell, ix, iz);
            let h1 = hash_u64(h0 ^ 0x517cc1b727220a95);
            let h2 = hash_u64(h1 ^ 0x94d049bb133111eb);

            // Base occupancy (~68% of lattice cells carry a grass tuft for natural clumping).
            if rand01(h0) > 0.68 {
                continue;
            }
            let lx = -half_s + (ix as f32 + 0.15 + 0.70 * rand01(h0.rotate_left(13))) * slot;
            let lz = -half_s + (iz as f32 + 0.15 + 0.70 * rand01(h0.rotate_left(29))) * slot;
            let (ly, normal) = sample_pack_ground(pack, size, lx, lz);
            // Grass grows on flats/gentle slopes, never steep rock faces.
            if normal.y < 0.84 {
                continue;
            }
            if footprints.iter().any(|fp| fp.blocks(lx, ly, lz)) {
                continue;
            }
            let world_p = offset + Vec3::new(lx, ly, lz);
            let dist = (world_p - eye).length();
            if dist > max_dist {
                continue;
            }
            let fade = 1.0 - smoothstep(fade_start, max_dist, dist);
            if fade <= 0.02 || rand01(h1) > fade * 1.15 {
                continue;
            }

            // Sample page biome tint for natural meadow vs dry coastal grass colours.
            let base_rgb = page.map_or(0x5b783e, |p| {
                let gx = i64::from(pack.cell[0]) * p.segments
                    + ((lx / size) * p.segments as f32).round() as i64;
                let gz = i64::from(pack.cell[2]) * p.segments
                    + ((lz / size) * p.segments as f32).round() as i64;
                let li = ((gx - (p.origin[0] * p.segments - p.segments / 2)) / p.stride).clamp(0, p.side - 1);
                let lj = ((gz - (p.origin[1] * p.segments - p.segments / 2)) / p.stride).clamp(0, p.side - 1);
                p.colors[(lj * p.side + li) as usize]
            });
            let r0 = ((base_rgb >> 16) & 255) as f32;
            let g0 = ((base_rgb >> 8) & 255) as f32;
            let b0 = (base_rgb & 255) as f32;
            // Subtle deterministic organic variation (slightly livelier/brighter than soil turf).
            let shade = 0.86 + 0.28 * rand01(h2);
            let warm = (rand01(h2.rotate_left(19)) - 0.5) * 14.0;
            let r = (r0 * shade * 0.94 + warm).clamp(18.0, 235.0) as u32;
            let g = (g0 * shade * 1.06 + warm * 0.35).clamp(24.0, 240.0) as u32;
            let b = (b0 * shade * 0.84).clamp(12.0, 210.0) as u32;
            let rgb24 = (r << 16) | (g << 8) | b;

            let yaw = rand01(h1.rotate_left(21)) * std::f32::consts::TAU;
            let tilt = Quat::from_rotation_arc(Vec3::Y, normal.lerp(Vec3::Y, 0.55).normalize_or(Vec3::Y));
            let rot = (tilt * Quat::from_rotation_y(yaw)).normalize();
            let scale_fade = 0.55 + 0.45 * fade;
            let radius = (0.26 + 0.20 * rand01(h1.rotate_left(7))) * scale_fade;
            let height = (0.30 + 0.32 * rand01(h2.rotate_left(11))) * scale_fade;

            out.push(GpuInstance {
                centre_mode: [world_p.x, world_p.y - 0.03, world_p.z, MODE_VEGETATION],
                rot: [rot.x, rot.y, rot.z, rot.w],
                half_color: [radius, height, radius, rgb24 as f32],
                material: [0.86, 0.0, 0.0, fade],
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Procedural Built-in Unit Meshes (7 shapes)
// ---------------------------------------------------------------------------

/// Generate the 7 built-in unit procedural shapes:
/// 0: Box, 1: Geodesic Sphere (icosahedron), 2: Cylinder/Pillar,
/// 3: Capsule, 4: Cone/Tree Canopy, 5: Plane/Slab, 6: Grass Tuft (3-blade clump).
pub(crate) fn build_builtin_shapes() -> [(Vec<[f32; 6]>, Vec<u32>); BUILTIN_SHAPES] {
    [
        build_box(),
        build_icosphere(),
        build_cylinder(),
        build_capsule(),
        build_cone(),
        build_plane(),
        build_grass_tuft(),
    ]
}

fn build_box() -> (Vec<[f32; 6]>, Vec<u32>) {
    let mut v = Vec::with_capacity(24);
    let mut i = Vec::with_capacity(36);
    for (n, u, w) in [
        (Vec3::X, Vec3::Y, Vec3::Z),
        (Vec3::NEG_X, Vec3::Z, Vec3::Y),
        (Vec3::Y, Vec3::Z, Vec3::X),
        (Vec3::NEG_Y, Vec3::X, Vec3::Z),
        (Vec3::Z, Vec3::X, Vec3::Y),
        (Vec3::NEG_Z, Vec3::Y, Vec3::X),
    ] {
        let b = v.len() as u32;
        for (a, c) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            let p = n + u * a + w * c;
            v.push([p.x, p.y, p.z, n.x, n.y, n.z]);
        }
        i.extend([b, b + 1, b + 2, b, b + 2, b + 3]);
    }
    (v, i)
}

/// 1-subdivision geodesic icosahedron (42 vertices, 80 triangles, uniform poles).
fn build_icosphere() -> (Vec<[f32; 6]>, Vec<u32>) {
    let t = (1.0 + 5.0_f32.sqrt()) * 0.5;
    let raw = [
        Vec3::new(-1.0, t, 0.0), Vec3::new(1.0, t, 0.0), Vec3::new(-1.0, -t, 0.0), Vec3::new(1.0, -t, 0.0),
        Vec3::new(0.0, -1.0, t), Vec3::new(0.0, 1.0, t), Vec3::new(0.0, -1.0, -t), Vec3::new(0.0, 1.0, -t),
        Vec3::new(t, 0.0, -1.0), Vec3::new(t, 0.0, 1.0), Vec3::new(-t, 0.0, -1.0), Vec3::new(-t, 0.0, 1.0),
    ];
    let mut pts: Vec<Vec3> = raw.into_iter().map(Vec3::normalize).collect();
    let base_tris: [[u32; 3]; 20] = [
        [0, 11, 5], [0, 5, 1], [0, 1, 7], [0, 7, 10], [0, 10, 11],
        [1, 5, 9], [5, 11, 4], [11, 10, 2], [10, 7, 6], [7, 1, 8],
        [3, 9, 4], [3, 4, 2], [3, 2, 6], [3, 6, 8], [3, 8, 9],
        [4, 9, 5], [2, 4, 11], [6, 2, 10], [8, 6, 7], [9, 8, 1],
    ];
    let mut mid_cache = BTreeMap::<(u32, u32), u32>::new();
    let mut midpoint = |a: u32, b: u32, pts: &mut Vec<Vec3>| -> u32 {
        let key = if a < b { (a, b) } else { (b, a) };
        if let Some(&idx) = mid_cache.get(&key) {
            return idx;
        }
        let m = (pts[a as usize] + pts[b as usize]).normalize();
        let idx = pts.len() as u32;
        pts.push(m);
        mid_cache.insert(key, idx);
        idx
    };
    let mut idx = Vec::with_capacity(80 * 3);
    for [a, b, c] in base_tris {
        let ab = midpoint(a, b, &mut pts);
        let bc = midpoint(b, c, &mut pts);
        let ca = midpoint(c, a, &mut pts);
        idx.extend([a, ab, ca, b, bc, ab, c, ca, bc, ab, bc, ca]);
    }
    let verts = pts.into_iter().map(|p| [p.x, p.y, p.z, p.x, p.y, p.z]).collect();
    (verts, idx)
}

fn build_cylinder() -> (Vec<[f32; 6]>, Vec<u32>) {
    let segs = 16u32;
    let mut v = Vec::new();
    let mut idx = Vec::new();
    for s in 0..=segs {
        let a = std::f32::consts::TAU * s as f32 / segs as f32;
        let (x, z) = (a.cos(), a.sin());
        v.push([x, -1.0, z, x, 0.0, z]);
        v.push([x, 1.0, z, x, 0.0, z]);
    }
    for s in 0..segs {
        let a = s * 2;
        idx.extend([a, a + 1, a + 2, a + 2, a + 1, a + 3]);
    }
    for y in [-1.0_f32, 1.0] {
        let c = v.len() as u32;
        v.push([0.0, y, 0.0, 0.0, y, 0.0]);
        for s in 0..=segs {
            let a = std::f32::consts::TAU * s as f32 / segs as f32;
            v.push([a.cos(), y, a.sin(), 0.0, y, 0.0]);
        }
        for s in 0..segs {
            if y > 0.0 {
                idx.extend([c, c + 2 + s, c + 1 + s]);
            } else {
                idx.extend([c, c + 1 + s, c + 2 + s]);
            }
        }
    }
    (v, idx)
}

/// Unit capsule fitting `[-1, 1]^3` (hemispheres of height 0.5 at top/bottom + barrel `[-0.5, 0.5]`).
fn build_capsule() -> (Vec<[f32; 6]>, Vec<u32>) {
    let segs = 14u32;
    let hemi = 4u32;
    let mut rings: Vec<(f32, f32, f32, f32)> = Vec::new(); // (y, r, ny, nr)
    // Top hemisphere: y in [0.5, 1.0]
    for k in 0..=hemi {
        let t = (std::f32::consts::FRAC_PI_2) * k as f32 / hemi as f32;
        rings.push((0.5 + 0.5 * t.cos(), t.sin(), t.cos(), t.sin()));
    }
    // Bottom hemisphere: y in [-0.5, -1.0]
    for k in 0..=hemi {
        let t = (std::f32::consts::FRAC_PI_2) * k as f32 / hemi as f32;
        rings.push((-0.5 - 0.5 * t.sin(), t.cos(), -t.sin(), t.cos()));
    }
    let mut v = Vec::new();
    let mut idx = Vec::new();
    for &(y, r, ny, nr) in &rings {
        for s in 0..=segs {
            let a = std::f32::consts::TAU * s as f32 / segs as f32;
            let (ca, sa) = (a.cos(), a.sin());
            let n = Vec3::new(nr * ca, ny, nr * sa).normalize_or(Vec3::Y);
            v.push([r * ca, y, r * sa, n.x, n.y, n.z]);
        }
    }
    let row = segs + 1;
    for r in 0..(rings.len() as u32 - 1) {
        for s in 0..segs {
            let a = r * row + s;
            let b = a + row;
            idx.extend([a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    (v, idx)
}

/// Unit cone / tree canopy fitting `[-1, 1]^3` (apex at `+1`, circular base at `-1`).
fn build_cone() -> (Vec<[f32; 6]>, Vec<u32>) {
    let segs = 16u32;
    let mut v = Vec::new();
    let mut idx = Vec::new();
    let slope_len = (1.0_f32 + 0.25).sqrt(); // radius 1, height 2 -> normal ratio (2, 1)
    let ny = 1.0 / (5.0_f32).sqrt();
    let nr = 2.0 / (5.0_f32).sqrt();
    let _ = slope_len;
    for s in 0..segs {
        let a0 = std::f32::consts::TAU * s as f32 / segs as f32;
        let a1 = std::f32::consts::TAU * (s + 1) as f32 / segs as f32;
        let am = 0.5 * (a0 + a1);
        let base = v.len() as u32;
        v.push([0.0, 1.0, 0.0, nr * am.cos(), ny, nr * am.sin()]);
        v.push([a0.cos(), -1.0, a0.sin(), nr * a0.cos(), ny, nr * a0.sin()]);
        v.push([a1.cos(), -1.0, a1.sin(), nr * a1.cos(), ny, nr * a1.sin()]);
        idx.extend([base, base + 2, base + 1]);
    }
    let c = v.len() as u32;
    v.push([0.0, -1.0, 0.0, 0.0, -1.0, 0.0]);
    for s in 0..=segs {
        let a = std::f32::consts::TAU * s as f32 / segs as f32;
        v.push([a.cos(), -1.0, a.sin(), 0.0, -1.0, 0.0]);
    }
    for s in 0..segs {
        idx.extend([c, c + 1 + s, c + 2 + s]);
    }
    (v, idx)
}

/// Thin slab/plane fitting `[-1, 1]` in XZ and `[-0.12, 0.12]` in Y (solid from every angle).
fn build_plane() -> (Vec<[f32; 6]>, Vec<u32>) {
    let (mut v, i) = build_box();
    for vert in &mut v {
        vert[1] *= 0.12;
    }
    (v, i)
}

/// Three crossed, curved, tapered grass blades anchored at `y = 0` rising to `y = 1`.
fn build_grass_tuft() -> (Vec<[f32; 6]>, Vec<u32>) {
    let mut v = Vec::new();
    let mut idx = Vec::new();
    let blades = [
        (0.0_f32, 0.0_f32, 0.0_f32, 1.0_f32),
        (std::f32::consts::TAU / 3.0, 0.18, -0.10, 0.92),
        (2.0 * std::f32::consts::TAU / 3.0, -0.16, 0.14, 0.85),
    ];
    for (angle, ox, oz, h_scale) in blades {
        let (ca, sa) = (angle.cos(), angle.sin());
        let right = Vec3::new(ca, 0.0, sa);
        let fwd = Vec3::new(-sa, 0.0, ca);
        let base = v.len() as u32;
        // 3-tier tapered curved blade: bottom (y=0), mid (y=0.52), tip (y=1.0).
        let w0 = 0.24;
        let w1 = 0.15;
        let p_bl = Vec3::new(ox, 0.0, oz) - right * w0;
        let p_br = Vec3::new(ox, 0.0, oz) + right * w0;
        let p_ml = Vec3::new(ox, 0.52 * h_scale, oz) - right * w1 + fwd * 0.14;
        let p_mr = Vec3::new(ox, 0.52 * h_scale, oz) + right * w1 + fwd * 0.14;
        let p_tip = Vec3::new(ox, 1.0 * h_scale, oz) + fwd * 0.36;
        let n_low = (Vec3::Y * 0.8 + fwd * 0.6).normalize();
        let n_mid = (Vec3::Y * 0.88 + fwd * 0.45).normalize();
        let n_tip = Vec3::Y;
        for (p, n) in [(p_bl, n_low), (p_br, n_low), (p_ml, n_mid), (p_mr, n_mid), (p_tip, n_tip)] {
            v.push([p.x, p.y, p.z, n.x, n.y, n.z]);
        }
        idx.extend([
            base, base + 1, base + 3,
            base, base + 3, base + 2,
            base + 2, base + 3, base + 4,
        ]);
    }
    (v, idx)
}
