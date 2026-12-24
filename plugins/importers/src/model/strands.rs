//! Hair that grows strands on its cards when it is imported.
//!
//! `groom` on a hair material asks for it. The cards stay as they are and
//! the strands join them as a second piece of the detailed level. The player
//! draws the strands over the cards once the hair is large on screen.
use super::*;
use art::visual::groom::{self, CardGroomMetadata, Pigment, Spec};

/// Maximum Alembic `.abc` byte size inspected during import metadata cooking.
pub(super) const MAX_GROOM_BYTES: usize = 1024 * 1024 * 1024;
const MAX_OGAWA_NODES: usize = 1_048_576;
const MAX_OGAWA_DEPTH: usize = 64;
const MAX_OGAWA_DATA_BYTES: usize = 512 * 1024 * 1024;
const MAX_ALEMBIC_CURVES: usize = 64_000_000;
const HDF5_MAGIC: [u8; 8] = [0x89, b'H', b'D', b'F', b'\r', b'\n', 0x1a, b'\n'];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Setting {
    /// Zero grows by the width of the cards.
    pub strands: u32,
    pub segments: u32,
    /// Least root width in metres.
    pub width: f32,
    pub cover: f32,
    /// Most the width grows to, in metres.
    pub widest: f32,
    /// How far a strand may sink under a curved card, in metres.
    pub sag: f32,
    /// Spread above the cards in metres.
    pub depth: f32,
    pub taper: f32,
    pub clump: f32,
    pub spread: f32,
    /// Width of the hair on screen at which strands join the cards.
    pub pixels: f32,
    pub seed: u32,
}
impl Default for Setting {
    fn default() -> Self {
        let spec = Spec::default();
        Self {
            strands: 0,
            segments: spec.segments,
            width: spec.width,
            cover: spec.cover,
            widest: spec.widest,
            sag: spec.sag,
            depth: spec.depth,
            taper: spec.taper,
            clump: spec.clump,
            spread: spec.spread,
            pixels: 280.,
            seed: spec.seed,
        }
    }
}
impl Setting {
    /// `true` takes every default, `false` or `null` grows nothing.
    pub fn parse(value: &Value) -> Result<Option<Self>> {
        let mut setting = Self::default();
        let fields = match value {
            Value::Null | Value::Bool(false) => return Ok(None),
            Value::Bool(true) => return Ok(Some(setting)),
            Value::Object(fields) => fields,
            _ => bail!("groom must be true, false or an object"),
        };
        for (key, value) in fields {
            let number = value.as_f64().filter(|v| v.is_finite());
            let within = |lo: f64, hi: f64| {
                number
                    .filter(|v| (lo..=hi).contains(v))
                    .with_context(|| format!("groom.{key} must be in {lo}..{hi}"))
            };
            match key.as_str() {
                "strands" => {
                    setting.strands =
                        within(1., groom::MAX_DENSITY_STRANDS as f64)?.round() as u32
                }
                "segments" => {
                    setting.segments =
                        within(1., groom::MAX_STRAND_SEGMENTS as f64)?.round() as u32
                }
                "widthMm" => setting.width = within(0.01, 5.)? as f32 * 1e-3,
                "cover" => setting.cover = within(0., 16.)? as f32,
                "widestMm" => setting.widest = within(0.01, 5.)? as f32 * 1e-3,
                "sagMm" => setting.sag = within(0.05, 50.)? as f32 * 1e-3,
                "depthMm" => setting.depth = within(0., 50.)? as f32 * 1e-3,
                "taper" => setting.taper = within(0., 1.)? as f32,
                "clump" => setting.clump = within(0., 1.)? as f32,
                "spread" => setting.spread = within(0., 1.)? as f32,
                "pixels" => setting.pixels = within(1., 8192.)? as f32,
                "seed" => setting.seed = within(0., u32::MAX as f64)?.round() as u32,
                _ => bail!("unknown groom setting {key}"),
            }
        }
        Ok(Some(setting))
    }
}

#[derive(Default)]
pub(super) struct Summary {
    pub strands: usize,
    pub cards: usize,
    pub bare: usize,
    pub vertices: usize,
    pub triangles: usize,
    /// Summed strand length in metres.
    pub length: f32,
    pub width: f32,
    pub pixels: f32,
}
impl Summary {
    pub fn add(&mut self, other: &Self) {
        self.strands += other.strands;
        self.cards += other.cards;
        self.bare += other.bare;
        self.vertices += other.vertices;
        self.triangles += other.triangles;
        self.length += other.length;
        self.width = self.width.max(other.width);
        self.pixels = if self.pixels > 0. { self.pixels.min(other.pixels) } else { other.pixels };
    }
    pub fn report(&self) -> Value {
        json!({"strands":self.strands,"cards":self.cards,"bare":self.bare,"vertices":self.vertices,"triangles":self.triangles,
            "meanLengthMm":((self.length / self.strands.max(1) as f32) as f64 * 1e4).round() / 10.,
            "widthMm":(self.width as f64 * 1e6).round() / 1e3,"pixels":self.pixels})
    }
}

/// Strands to a metre of card width when a material asks for no number, and
/// the most a whole model grows that way. One strand costs about a kilobyte.
pub(super) const DENSITY: f32 = 18_000.;
pub(super) const BUDGET: f32 = 12_000.;
/// What a piece would grow at that density.
pub(super) fn wanted(card: &RawPiece, setting: &Setting, unit: f32) -> f32 {
    if setting.strands > 0 {
        return 0.;
    }
    groom::across(&card.vertices, &card.indices) * unit * DENSITY
}

/// The strands of one hair piece and the single point that stands in for
/// them in the reduced level, where only cards draw. `unit` is metres per
/// unit of the piece's vertices. `share` scales the number a piece grows
/// when it asked for none, so a model's hair, beard and whiskers stay
/// within one budget.
pub(super) fn grow(card: &RawPiece, setting: &Setting, unit: f32, share: f32, pigment: Option<&Pigment>) -> Option<(RawPiece, RawPiece, Summary)> {
    let unit = if unit.is_finite() && unit > 0. { unit } else { 1. };
    let spec = Spec {
        strands: setting.strands,
        density: DENSITY * unit * share,
        segments: setting.segments,
        width: setting.width / unit,
        cover: setting.cover,
        widest: setting.widest / unit,
        sag: setting.sag / unit,
        depth: setting.depth / unit,
        taper: setting.taper,
        clump: setting.clump,
        spread: setting.spread,
        // Well under the card's own test, which each painted hair passes
        // and the mean of hairs and gaps does not.
        bare: (0.25 * card.material.cutoff).max(0.03),
        seed: setting.seed,
    };
    let grown = groom::grow(&card.vertices, &card.indices, &spec, pigment);
    if grown.strands == 0 {
        return None;
    }
    let targets = card
        .targets
        .iter()
        .map(|shape| {
            grown
                .anchors
                .iter()
                .map(|anchor| {
                    let mut delta = RawDelta { position: Vec3::ZERO, normal: Vec3::ZERO };
                    for (&i, &w) in anchor.corners.iter().zip(&anchor.weights) {
                        delta.position += shape[i as usize].position * w;
                        delta.normal += shape[i as usize].normal * w;
                    }
                    delta
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    // The strands carry the texture's colour themselves and need no test.
    let mut material = card.material.clone();
    material.texture = None;
    material.emissive_map = None;
    material.relief_map = None;
    material.height = 0.;
    material.layer_map = None;
    material.layer_edge = [0.; 2];
    (material.stretched_map, material.compressed_map) = (None, None);
    material.emissive_average = None;
    material.cutoff = 0.;
    material.blend = false;
    material.color[3] = 1.;
    let summary = Summary {
        strands: grown.strands,
        cards: grown.cards,
        bare: grown.bare,
        vertices: grown.vertices.len(),
        triangles: grown.indices.len() / 3,
        length: grown.length * unit,
        width: grown.width * unit,
        pixels: setting.pixels,
    };
    let stub = RawPiece {
        vertices: vec![grown.vertices[0]],
        targets: targets.iter().map(|shape| vec![RawDelta { position: shape[0].position, normal: shape[0].normal }]).collect(),
        indices: vec![0, 0, 0],
        node: card.node,
        skin: card.skin,
        material: material.clone(),
        material_name: card.material_name.clone(),
        tress: Some(Tress::Strands),
    };
    let strands = RawPiece {
        vertices: grown.vertices,
        targets,
        indices: grown.indices,
        node: card.node,
        skin: card.skin,
        material,
        material_name: card.material_name.clone(),
        tress: Some(Tress::Strands),
    };
    Some((strands, stub, summary))
}

/// Readiness state for hair strand / groom assets in an imported character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GroomReadiness {
    /// Strands are actively grown/cooked for close-up rendering over cards.
    ReadyStrands,
    /// Alembic strand groom metadata was inspected and paired with fallback hair cards.
    ReadyFallbackCards,
    /// Alembic curve/guide metadata was inspected, but no fallback hair cards are present.
    MetadataOnly,
    /// Hair cards are present with valid coverage and flow metadata (no `.abc` strand file).
    CardsOnly,
    /// Hair cards are present, but lack an alpha coverage map for clean strand trimming.
    MissingCoverage,
    /// Groom file could not be parsed as Alembic curves and has no fallback hair cards.
    Unsupported,
}

impl GroomReadiness {
    pub fn label(self) -> &'static str {
        match self {
            Self::ReadyStrands => "ready-strands",
            Self::ReadyFallbackCards => "ready-fallback-cards",
            Self::MetadataOnly => "metadata-only",
            Self::CardsOnly => "cards-only",
            Self::MissingCoverage => "missing-coverage",
            Self::Unsupported => "unsupported",
        }
    }
}

/// Inspected metadata from an Alembic (`.abc`) hair strand groom archive entry.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct AlembicGroomInfo {
    pub path: String,
    pub bytes: usize,
    pub container: String,
    pub valid_header: bool,
    pub object_count: usize,
    pub curve_count: usize,
    pub control_points: usize,
    pub guide_count: usize,
    pub guide_roots: Vec<[f32; 3]>,
    pub min_width_mm: Option<f32>,
    pub max_width_mm: Option<f32>,
    pub has_width: bool,
    pub has_flow: bool,
    pub has_root_uv: bool,
    pub has_guide_flags: bool,
    pub has_group_id: bool,
    pub detected_attributes: Vec<String>,
    pub issues: Vec<String>,
}

/// Cooked groom metadata and fallback card linkage summary for one hair card piece.
#[derive(Clone, Debug)]
pub(super) struct CardLinkInfo {
    pub mesh: String,
    pub material: String,
    pub part: String,
    pub has_coverage: bool,
    pub metadata: CardGroomMetadata,
    pub grown_strands: usize,
}

fn read_u64_le(bytes: &[u8], off: usize) -> Option<u64> {
    let slice = bytes.get(off..off.checked_add(8)?)?;
    Some(u64::from_le_bytes(slice.try_into().ok()?))
}

fn read_ogawa_data<'a>(bytes: &'a [u8], off: usize) -> Option<&'a [u8]> {
    if off == 0 {
        return Some(&[]);
    }
    let size = read_u64_le(bytes, off)? as usize;
    if size > MAX_OGAWA_DATA_BYTES {
        return None;
    }
    let start = off.checked_add(8)?;
    let end = start.checked_add(size)?;
    bytes.get(start..end)
}

fn ascii_contains_ci(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

fn scan_groom_markers(data: &[u8], info: &mut AlembicGroomInfo, attrs: &mut BTreeSet<String>) {
    for (needle, label) in [
        (&b"AbcGeom_Curves"[..], "AbcGeom_Curves"),
        (&b"groom_width"[..], "groom_width"),
        (&b"groom_root_uv"[..], "groom_root_uv"),
        (&b"groom_guide"[..], "groom_guide"),
        (&b"groom_group_id"[..], "groom_group_id"),
        (&b"groom_group_name"[..], "groom_group_name"),
        (&b"groom_id"[..], "groom_id"),
        (&b"groom_flow"[..], "groom_flow"),
        (&b"groom_color"[..], "groom_color"),
        (&b"groom_melanin"[..], "groom_melanin"),
        (&b"groom_roughness"[..], "groom_roughness"),
    ] {
        if ascii_contains_ci(data, needle) {
            attrs.insert(label.to_string());
        }
    }
    if attrs.contains("groom_width") {
        info.has_width = true;
    }
    if attrs.contains("groom_root_uv") {
        info.has_root_uv = true;
    }
    if attrs.contains("groom_guide") {
        info.has_guide_flags = true;
    }
    if attrs.contains("groom_group_id") || attrs.contains("groom_group_name") {
        info.has_group_id = true;
    }
    if attrs.contains("groom_flow") {
        info.has_flow = true;
    }
}

fn decode_nvertices(raw: &[u8]) -> Option<Vec<u32>> {
    // Support raw i32 LE array or Alembic's 16-byte hash-prefixed sample payload.
    for payload in [raw, raw.get(16..).unwrap_or(&[])] {
        if payload.len() < 4 || payload.len() % 4 != 0 {
            continue;
        }
        let n = payload.len() / 4;
        if n > MAX_ALEMBIC_CURVES {
            continue;
        }
        let mut counts = Vec::with_capacity(n);
        let mut ok = true;
        let mut total = 0usize;
        for chunk in payload.chunks_exact(4) {
            let v = i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            if !(2..=10_000).contains(&v) {
                ok = false;
                break;
            }
            total = total.saturating_add(v as usize);
            counts.push(v as u32);
        }
        if ok && !counts.is_empty() && total <= MAX_ALEMBIC_CURVES * 64 {
            return Some(counts);
        }
    }
    None
}

fn decode_f32_triples(raw: &[u8], expected_points: Option<usize>) -> Option<Vec<[f32; 3]>> {
    for payload in [raw, raw.get(16..).unwrap_or(&[])] {
        if payload.len() < 12 || payload.len() % 12 != 0 {
            continue;
        }
        let n = payload.len() / 12;
        if let Some(exp) = expected_points {
            if n != exp {
                continue;
            }
        }
        if n > MAX_ALEMBIC_CURVES * 64 {
            continue;
        }
        let mut pts = Vec::with_capacity(n);
        let mut ok = true;
        for chunk in payload.chunks_exact(12) {
            let x = f32::from_le_bytes(chunk[0..4].try_into().unwrap());
            let y = f32::from_le_bytes(chunk[4..8].try_into().unwrap());
            let z = f32::from_le_bytes(chunk[8..12].try_into().unwrap());
            if !x.is_finite() || !y.is_finite() || !z.is_finite() {
                ok = false;
                break;
            }
            pts.push([x, y, z]);
        }
        if ok && !pts.is_empty() {
            return Some(pts);
        }
    }
    None
}

fn decode_widths_mm(raw: &[u8], unit_to_mm: f32) -> Option<(f32, f32)> {
    for payload in [raw, raw.get(16..).unwrap_or(&[])] {
        if payload.len() < 4 || payload.len() % 4 != 0 {
            continue;
        }
        let mut lo = f32::MAX;
        let mut hi = 0.0f32;
        let mut valid = 0usize;
        for chunk in payload.chunks_exact(4) {
            let v = f32::from_le_bytes(chunk.try_into().unwrap());
            if !v.is_finite() || v <= 0. || v > 100. {
                valid = 0;
                break;
            }
            let mm = v * unit_to_mm;
            lo = lo.min(mm);
            hi = hi.max(mm);
            valid += 1;
        }
        if valid > 0 && lo.is_finite() && hi >= lo {
            return Some((
                (lo * 1000.).round() / 1000.,
                (hi * 1000.).round() / 1000.,
            ));
        }
    }
    None
}

fn decode_guide_flags(raw: &[u8], curve_count: usize) -> Option<usize> {
    if raw.is_empty() {
        return None;
    }
    // Check i32 flags first (`groom_guide` as Int32), then u8 flags.
    for payload in [raw, raw.get(16..).unwrap_or(&[])] {
        if curve_count > 0 && payload.len() == curve_count * 4 {
            let mut guides = 0usize;
            let mut ok = true;
            for chunk in payload.chunks_exact(4) {
                let v = i32::from_le_bytes(chunk.try_into().unwrap());
                if v < 0 || v > 1 {
                    ok = false;
                    break;
                }
                guides += (v == 1) as usize;
            }
            if ok {
                return Some(guides);
            }
        }
        if curve_count > 0 && payload.len() == curve_count && payload.iter().all(|&b| b <= 1) {
            return Some(payload.iter().filter(|&&b| b == 1).count());
        }
        if payload.len() == 4 {
            let v = i32::from_le_bytes(payload.try_into().unwrap());
            if v == 0 || v == 1 {
                return Some(if v == 1 { curve_count } else { 0 });
            }
        }
    }
    None
}

struct OgawaWalk<'a> {
    bytes: &'a [u8],
    visited: BTreeSet<usize>,
    nodes: usize,
    attrs: BTreeSet<String>,
    nvertices: Option<Vec<u32>>,
    positions: Option<Vec<[f32; 3]>>,
    widths_raw: Option<&'a [u8]>,
    guides_raw: Option<&'a [u8]>,
    unit_to_mm: f32,
}

impl<'a> OgawaWalk<'a> {
    fn walk_group(&mut self, off: usize, depth: usize, info: &mut AlembicGroomInfo) {
        if off == 0 || depth > MAX_OGAWA_DEPTH || self.nodes >= MAX_OGAWA_NODES {
            return;
        }
        if !self.visited.insert(off) {
            info.issues.push("cyclic Ogawa group reference ignored".into());
            return;
        }
        let Some(count_u64) = read_u64_le(self.bytes, off) else {
            info.issues.push("truncated Ogawa group header".into());
            return;
        };
        let count = (count_u64 as usize).min(MAX_OGAWA_NODES.saturating_sub(self.nodes));
        self.nodes += 1;
        info.object_count += 1;

        let mut direct_data: Vec<&'a [u8]> = Vec::new();
        let mut child_groups: Vec<usize> = Vec::new();
        for i in 0..count {
            let Some(entry_off) = off.checked_add(8).and_then(|base| base.checked_add(i * 8)) else {
                break;
            };
            let Some(handle) = read_u64_le(self.bytes, entry_off) else {
                info.issues.push("truncated Ogawa child table".into());
                break;
            };
            let is_data = (handle & (1u64 << 63)) != 0;
            let child_off = (handle & !(1u64 << 63)) as usize;
            if is_data {
                if let Some(data) = read_ogawa_data(self.bytes, child_off) {
                    direct_data.push(data);
                }
            } else if child_off != 0 {
                child_groups.push(child_off);
            }
        }

        for data in &direct_data {
            scan_groom_markers(data, info, &mut self.attrs);
            if ascii_contains_ci(data, b"units=m") || ascii_contains_ci(data, b"meter") {
                self.unit_to_mm = 1000.;
            }
        }

        // Recognize named Ogawa property groups: [name_data, payload_data, ...].
        if direct_data.len() >= 2 {
            let label = std::str::from_utf8(direct_data[0]).unwrap_or("").trim();
            let payload = direct_data[1];
            match label {
                "nVertices" | ".nVertices" => {
                    self.attrs.insert("nVertices".into());
                    if self.nvertices.is_none() {
                        self.nvertices = decode_nvertices(payload);
                    }
                }
                "P" | ".P" => {
                    self.attrs.insert("P".into());
                    if self.positions.is_none() {
                        let expected = self
                            .nvertices
                            .as_ref()
                            .map(|nv| nv.iter().map(|&c| c as usize).sum());
                        self.positions = decode_f32_triples(payload, expected);
                    }
                }
                "widths" | ".widths" | "groom_width" => {
                    self.attrs.insert(label.trim_start_matches('.').into());
                    info.has_width = true;
                    if self.widths_raw.is_none() {
                        self.widths_raw = Some(payload);
                    }
                }
                "groom_guide" => {
                    self.attrs.insert("groom_guide".into());
                    info.has_guide_flags = true;
                    if self.guides_raw.is_none() {
                        self.guides_raw = Some(payload);
                    }
                }
                "groom_root_uv" => {
                    self.attrs.insert("groom_root_uv".into());
                    info.has_root_uv = true;
                }
                "groom_flow" | "flow" => {
                    self.attrs.insert("groom_flow".into());
                    info.has_flow = true;
                }
                "groom_group_id" | "groom_group_name" => {
                    self.attrs.insert(label.into());
                    info.has_group_id = true;
                }
                _ => {}
            }
        }

        for child in child_groups {
            self.walk_group(child, depth + 1, info);
        }
    }
}

/// Inspect an Alembic (`.abc`) strand groom file in pure Rust within strict
/// memory and recursion bounds. Supports Ogawa binary containers, detects
/// HDF5 containers, and gracefully degrades for placeholders.
pub(super) fn inspect_alembic(path: &str, bytes: &[u8]) -> AlembicGroomInfo {
    let mut info = AlembicGroomInfo {
        path: path.to_string(),
        bytes: bytes.len(),
        ..Default::default()
    };
    if bytes.len() > MAX_GROOM_BYTES {
        info.container = "oversized".into();
        info.issues.push(format!(
            "groom file exceeds {} byte inspection limit",
            MAX_GROOM_BYTES
        ));
        return info;
    }
    if bytes.len() >= 16 && &bytes[..5] == b"Ogawa" {
        info.container = "ogawa".into();
        info.valid_header = true;
        let root_off = read_u64_le(bytes, 8).unwrap_or(0) as usize;
        if root_off == 0 || root_off >= bytes.len() {
            info.issues.push("Ogawa root group offset lies outside file".into());
            return info;
        }
        let mut walk = OgawaWalk {
            bytes,
            visited: BTreeSet::new(),
            nodes: 0,
            attrs: BTreeSet::new(),
            nvertices: None,
            positions: None,
            widths_raw: None,
            guides_raw: None,
            // Alembic grooms default to centimetres (1 cm = 10 mm).
            unit_to_mm: 10.0,
        };
        walk.walk_group(root_off, 0, &mut info);
        if let Some(counts) = &walk.nvertices {
            info.curve_count = counts.len();
            info.control_points = counts.iter().map(|&c| c as usize).sum();
        }
        if let Some(pts) = &walk.positions {
            if let Some(counts) = &walk.nvertices {
                let mut cursor = 0usize;
                let mut roots = Vec::new();
                let mut flow_valid = false;
                for &c in counts {
                    let len = c as usize;
                    if cursor + len <= pts.len() && len >= 2 {
                        let r = Vec3::from_array(pts[cursor]);
                        let next = Vec3::from_array(pts[cursor + 1]);
                        if r.distance_squared(next) > 1e-10 {
                            flow_valid = true;
                        }
                        roots.push(pts[cursor]);
                    }
                    cursor = cursor.saturating_add(len);
                }
                let stride = (roots.len() / groom::MAX_GUIDE_ROOTS).max(1);
                info.guide_roots = roots
                    .into_iter()
                    .enumerate()
                    .filter(|(i, _)| i % stride == 0)
                    .take(groom::MAX_GUIDE_ROOTS)
                    .map(|(_, p)| p)
                    .collect();
                info.has_flow |= flow_valid;
            } else if !pts.is_empty() {
                info.control_points = info.control_points.max(pts.len());
                info.guide_roots.push(pts[0]);
            }
        }
        if let Some(raw) = walk.widths_raw {
            if let Some((lo, hi)) = decode_widths_mm(raw, walk.unit_to_mm) {
                info.min_width_mm = Some(lo);
                info.max_width_mm = Some(hi);
                info.has_width = true;
            }
        }
        if let Some(raw) = walk.guides_raw {
            if let Some(guides) = decode_guide_flags(raw, info.curve_count) {
                info.guide_count = guides;
                info.has_guide_flags = true;
            }
        }
        info.detected_attributes = walk.attrs.into_iter().collect();
    } else if bytes.starts_with(&HDF5_MAGIC) {
        info.container = "hdf5".into();
        info.valid_header = true;
        let mut attrs = BTreeSet::new();
        let probe = &bytes[..bytes.len().min(512 * 1024)];
        scan_groom_markers(probe, &mut info, &mut attrs);
        info.detected_attributes = attrs.into_iter().collect();
        info.issues.push(
            "HDF5 Alembic curves are not decoded directly; export Ogawa .abc or hair cards".into(),
        );
    } else {
        info.container = "placeholder".into();
        info.valid_header = false;
        info.issues.push("file does not carry an Ogawa or HDF5 Alembic header".into());
    }
    info
}

/// Inspect a hair-card piece for cooked groom metadata (card count, estimated
/// curves, guide roots, width/flow attribute coverage) scaled into metres.
pub(super) fn inspect_card_piece(
    card: &RawPiece,
    unit: f32,
    setting: &Setting,
    mesh: &str,
    material: &str,
    part: &str,
    grown_strands: usize,
) -> CardLinkInfo {
    let unit = if unit.is_finite() && unit > 0. { unit } else { 1. };
    let spec = Spec {
        strands: setting.strands,
        density: DENSITY * unit,
        segments: setting.segments,
        width: setting.width / unit,
        cover: setting.cover,
        widest: setting.widest / unit,
        sag: setting.sag / unit,
        depth: setting.depth / unit,
        taper: setting.taper,
        clump: setting.clump,
        spread: setting.spread,
        bare: (0.25 * card.material.cutoff).max(0.03),
        seed: setting.seed,
    };
    let mut metadata = groom::inspect_cards(&card.vertices, &card.indices, &spec);
    // Normalize spatial outputs to metres so reports are unit-consistent.
    metadata.total_card_width *= unit;
    metadata.mean_card_length *= unit;
    metadata.attributes.min_width *= unit;
    metadata.attributes.max_width *= unit;
    metadata.attributes.mean_width *= unit;
    for root in &mut metadata.guide_roots {
        root.position = root.position.map(|c| c * unit);
        root.width *= unit;
        root.length *= unit;
    }
    CardLinkInfo {
        mesh: mesh.to_string(),
        material: material.to_string(),
        part: part.to_string(),
        has_coverage: card.material.cutoff > 0. || card.material.blend,
        metadata,
        grown_strands,
    }
}

fn name_tokens(s: &str) -> BTreeSet<String> {
    let leaf = s.rsplit('/').next().unwrap_or(s);
    let stem = leaf.rsplit_once('.').map_or(leaf, |x| x.0);
    stem.split(|c: char| !c.is_ascii_alphanumeric())
        .map(|w| w.to_ascii_lowercase())
        .filter(|w| !w.is_empty() && !matches!(w.as_str(), "hair" | "groom" | "cards" | "mesh" | "mi" | "skm" | "s" | "m" | "l"))
        .collect()
}

/// Pair Alembic `.abc` grooms with fallback hair card meshes and produce a
/// structured readiness report.
pub(super) fn build_groom_report(
    alembics: &[AlembicGroomInfo],
    cards: &[CardLinkInfo],
) -> (Value, GroomReadiness) {
    let mut linked_count = 0usize;
    let mut unlinked_count = 0usize;
    let mut total_curves = 0usize;
    let mut total_guide_roots = 0usize;
    let mut alembic_rows = Vec::with_capacity(alembics.len());

    for g in alembics {
        total_curves += g.curve_count;
        total_guide_roots += g.guide_roots.len();
        let g_tokens = name_tokens(&g.path);
        // Prefer the card mesh sharing the most name tokens (e.g. `bob`),
        // falling back to the first `hairCards` or `hairMesh` piece.
        let linked = cards
            .iter()
            .enumerate()
            .max_by_key(|(idx, c)| {
                let c_tokens = name_tokens(&c.mesh);
                let overlap = g_tokens.intersection(&c_tokens).count();
                let is_cards = usize::from(c.part == "hairCards");
                (overlap, is_cards, usize::from(c.has_coverage), std::cmp::Reverse(*idx))
            })
            .map(|(_, c)| c);

        let readiness = match linked {
            Some(c) if c.grown_strands > 0 => GroomReadiness::ReadyStrands,
            Some(c) if c.has_coverage => GroomReadiness::ReadyFallbackCards,
            Some(_) => GroomReadiness::MissingCoverage,
            None if g.curve_count > 0 || g.valid_header => GroomReadiness::MetadataOnly,
            None => GroomReadiness::Unsupported,
        };
        if linked.is_some() {
            linked_count += 1;
        } else {
            unlinked_count += 1;
        }

        let fallback = linked.map(|c| {
            json!({
                "linked": true,
                "mesh": c.mesh,
                "material": c.material,
                "part": c.part,
                "cardCount": c.metadata.card_count,
                "estimatedStrands": c.metadata.estimated_curves,
                "hasCoverage": c.has_coverage,
                "hasFlow": c.metadata.attributes.has_flow,
            })
        });
        alembic_rows.push(json!({
            "path": g.path,
            "bytes": g.bytes,
            "container": g.container,
            "validHeader": g.valid_header,
            "readiness": readiness.label(),
            "objectCount": g.object_count,
            "curveCount": g.curve_count,
            "controlPoints": g.control_points,
            "guideCount": g.guide_count,
            "guideRootSamples": g.guide_roots.len(),
            "attributes": {
                "width": g.has_width,
                "widthRangeMm": g.min_width_mm.zip(g.max_width_mm).map(|(a, b)| [
                    (a as f64 * 1000.).round() / 1000.,
                    (b as f64 * 1000.).round() / 1000.,
                ]),
                "flow": g.has_flow,
                "rootUv": g.has_root_uv,
                "guideFlags": g.has_guide_flags,
                "groupId": g.has_group_id,
                "detected": g.detected_attributes,
            },
            "fallbackCards": fallback.unwrap_or_else(|| json!({"linked": false})),
            "issues": g.issues,
        }));
    }

    let mut total_card_islands = 0usize;
    let mut estimated_card_strands = 0usize;
    let mut total_card_guides = 0usize;
    let mut card_rows = Vec::with_capacity(cards.len());
    for c in cards {
        total_card_islands += c.metadata.card_count;
        estimated_card_strands += c.metadata.estimated_curves;
        total_card_guides += c.metadata.guide_roots.len();
        let readiness = if c.grown_strands > 0 {
            GroomReadiness::ReadyStrands
        } else if c.has_coverage {
            GroomReadiness::CardsOnly
        } else {
            GroomReadiness::MissingCoverage
        };
        card_rows.push(json!({
            "mesh": c.mesh,
            "material": c.material,
            "part": c.part,
            "readiness": readiness.label(),
            "hasCoverage": c.has_coverage,
            "cardCount": c.metadata.card_count,
            "estimatedCurves": c.metadata.estimated_curves,
            "grownStrands": c.grown_strands,
            "guideRootSamples": c.metadata.guide_roots.len(),
            "totalCardWidthMm": (c.metadata.total_card_width as f64 * 1e4).round() / 10.,
            "meanCardLengthMm": (c.metadata.mean_card_length as f64 * 1e4).round() / 10.,
            "recommendedSpread": (c.metadata.recommended_spread as f64 * 1000.).round() / 1000.,
            "attributes": {
                "width": c.metadata.attributes.has_width,
                "widthRangeMm": [
                    (c.metadata.attributes.min_width as f64 * 1e6).round() / 1e3,
                    (c.metadata.attributes.max_width as f64 * 1e6).round() / 1e3,
                ],
                "flow": c.metadata.attributes.has_flow,
                "authoredFlowVertices": c.metadata.attributes.authored_flow_vertices,
                "uvFlowVertices": c.metadata.attributes.uv_flow_vertices,
                "totalVertices": c.metadata.attributes.total_vertices,
                "rootUv": c.metadata.attributes.has_root_uv,
            },
        }));
    }

    let overall = if cards.iter().any(|c| c.grown_strands > 0) {
        GroomReadiness::ReadyStrands
    } else if !alembics.is_empty() && linked_count == alembics.len() {
        if cards.iter().any(|c| c.has_coverage) {
            GroomReadiness::ReadyFallbackCards
        } else {
            GroomReadiness::MissingCoverage
        }
    } else if !alembics.is_empty() && linked_count > 0 {
        GroomReadiness::ReadyFallbackCards
    } else if !alembics.is_empty() {
        if alembics.iter().any(|g| g.curve_count > 0 || g.valid_header) {
            GroomReadiness::MetadataOnly
        } else {
            GroomReadiness::Unsupported
        }
    } else if !cards.is_empty() {
        if cards.iter().any(|c| c.has_coverage) {
            GroomReadiness::CardsOnly
        } else {
            GroomReadiness::MissingCoverage
        }
    } else {
        GroomReadiness::Unsupported
    };

    let report = json!({
        "readiness": overall.label(),
        "alembicGrooms": alembic_rows,
        "cardMeshes": card_rows,
        "summary": {
            "totalAlembicGrooms": alembics.len(),
            "totalCurves": total_curves,
            "totalAlembicGuideRoots": total_guide_roots,
            "totalCardMeshes": cards.len(),
            "totalCardIslands": total_card_islands,
            "totalCardGuideRoots": total_card_guides,
            "estimatedCardStrands": estimated_card_strands,
            "linkedFallbackCards": linked_count,
            "unlinkedGrooms": unlinked_count,
        },
    });
    (report, overall)
}

/// A simulatable guide-strand polyline extracted from an Alembic `.abc` groom
/// or fallback hair-card metadata, stored in local scalp/head metres.
#[allow(dead_code)]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GuideChain {
    pub points: Vec<[f32; 3]>,
    pub rest_lengths: Vec<f32>,
    pub width: f32,
    pub is_guide: bool,
}

/// Set of guide-strand chains ready for presentation Verlet/XPBD hair simulation.
#[allow(dead_code)]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroomGuideRig {
    pub chains: Vec<GuideChain>,
    pub unit_scale: f32,
}

/// Skinning weights binding one render hair-card or ribbon vertex to up to 4
/// simulated guide-strand chains for smooth real-time deformation.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StrandSkinBinding {
    pub guides: [u32; 4],
    pub t: [f32; 4],
    pub weights: [f32; 4],
}

#[allow(dead_code)]
fn decode_guide_mask(raw: &[u8], curve_count: usize) -> Option<Vec<bool>> {
    if raw.is_empty() || curve_count == 0 {
        return None;
    }
    for payload in [raw, raw.get(16..).unwrap_or(&[])] {
        if payload.len() == curve_count * 4 {
            let mut mask = Vec::with_capacity(curve_count);
            let mut ok = true;
            for chunk in payload.chunks_exact(4) {
                let v = i32::from_le_bytes(chunk.try_into().unwrap());
                if !(0..=1).contains(&v) {
                    ok = false;
                    break;
                }
                mask.push(v == 1);
            }
            if ok {
                return Some(mask);
            }
        }
        if payload.len() == curve_count && payload.iter().all(|&b| b <= 1) {
            return Some(payload.iter().map(|&b| b == 1).collect());
        }
    }
    None
}

/// Extract simulatable guide-strand polyline chains directly from an Ogawa
/// Alembic (`.abc`) groom buffer. Prefers curves flagged by `groom_guide == 1`
/// when present and scales vertex positions by `unit_scale` (e.g. `0.01` for
/// centimetre grooms or `1.0` for metre grooms).
#[allow(dead_code)]
pub fn extract_alembic_guides(bytes: &[u8], max_guides: usize, unit_scale: f32) -> GroomGuideRig {
    let scale = if unit_scale.is_finite() && unit_scale > 0. {
        unit_scale
    } else {
        0.01
    };
    let mut rig = GroomGuideRig {
        chains: Vec::new(),
        unit_scale: scale,
    };
    if bytes.len() > MAX_GROOM_BYTES || bytes.len() < 16 || &bytes[..5] != b"Ogawa" || max_guides == 0
    {
        return rig;
    }
    let root_off = read_u64_le(bytes, 8).unwrap_or(0) as usize;
    if root_off == 0 || root_off >= bytes.len() {
        return rig;
    }
    let mut info = AlembicGroomInfo::default();
    let mut walk = OgawaWalk {
        bytes,
        visited: BTreeSet::new(),
        nodes: 0,
        attrs: BTreeSet::new(),
        nvertices: None,
        positions: None,
        widths_raw: None,
        guides_raw: None,
        unit_to_mm: scale * 1000.0,
    };
    walk.walk_group(root_off, 0, &mut info);
    let (Some(counts), Some(pts)) = (walk.nvertices, walk.positions) else {
        return rig;
    };
    let guide_mask = walk
        .guides_raw
        .and_then(|raw| decode_guide_mask(raw, counts.len()));
    let has_flagged = guide_mask
        .as_ref()
        .is_some_and(|m| m.iter().any(|&flag| flag));
    let mean_width = walk
        .widths_raw
        .and_then(|raw| decode_widths_mm(raw, walk.unit_to_mm))
        .map_or(1.5e-4, |(lo, hi)| 0.5 * (lo + hi) * 1e-3);

    let mut candidates = Vec::new();
    let mut cursor = 0usize;
    for (idx, &c) in counts.iter().enumerate() {
        let len = c as usize;
        if cursor + len <= pts.len() && len >= 2 {
            let flagged = guide_mask
                .as_ref()
                .and_then(|m| m.get(idx).copied())
                .unwrap_or(false);
            if !has_flagged || flagged {
                candidates.push((cursor, len, flagged));
            }
        }
        cursor = cursor.saturating_add(len);
    }
    let stride = (candidates.len() / max_guides).max(1);
    for (i, &(start, len, flagged)) in candidates.iter().enumerate() {
        if i % stride != 0 || rig.chains.len() >= max_guides {
            continue;
        }
        let mut points = Vec::with_capacity(len);
        let mut rest_lengths = Vec::with_capacity(len.saturating_sub(1));
        for p in &pts[start..start + len] {
            points.push([p[0] * scale, p[1] * scale, p[2] * scale]);
        }
        for seg in points.windows(2) {
            let a = Vec3::from_array(seg[0]);
            let b = Vec3::from_array(seg[1]);
            rest_lengths.push(a.distance(b).max(1e-4));
        }
        rig.chains.push(GuideChain {
            points,
            rest_lengths,
            width: mean_width,
            is_guide: flagged || !has_flagged,
        });
    }
    rig
}

/// Synthesize simulatable guide-strand chains from cooked `CardGroomMetadata`
/// guide roots so hair-card characters without `.abc` files also simulate smoothly.
#[allow(dead_code)]
pub fn guides_from_card_metadata(meta: &CardGroomMetadata, segments: usize) -> GroomGuideRig {
    let segs = segments.clamp(2, groom::MAX_STRAND_SEGMENTS as usize);
    let mut chains = Vec::with_capacity(meta.guide_roots.len());
    for root in &meta.guide_roots {
        let origin = Vec3::from_array(root.position);
        let dir = Vec3::from_array(root.direction).normalize_or(Vec3::NEG_Y);
        let total_len = root.length.max(0.02);
        let seg_len = total_len / segs as f32;
        let mut points = Vec::with_capacity(segs + 1);
        for k in 0..=segs {
            points.push((origin + dir * (seg_len * k as f32)).to_array());
        }
        chains.push(GuideChain {
            points,
            rest_lengths: vec![seg_len; segs],
            width: root.width.max(1e-4),
            is_guide: true,
        });
    }
    GroomGuideRig {
        chains,
        unit_scale: 1.0,
    }
}

/// Bind render hair-card or grown-strand vertices to their `k_nearest` (`1..=4`)
/// guide-strand chains using inverse-distance weights and closest segment parameter `t`.
#[allow(dead_code)]
pub fn bind_card_vertices_to_guides(
    vertices: &[ModelVertex],
    rig: &GroomGuideRig,
    k_nearest: usize,
) -> Vec<StrandSkinBinding> {
    let k = k_nearest.clamp(1, 4);
    if rig.chains.is_empty() {
        return vec![StrandSkinBinding::default(); vertices.len()];
    }
    vertices
        .iter()
        .map(|v| {
            let p = Vec3::from_array(v.pos);
            let mut best: Vec<(f32, u32, f32)> = Vec::with_capacity(rig.chains.len());
            for (g_idx, chain) in rig.chains.iter().enumerate() {
                if chain.points.len() < 2 {
                    continue;
                }
                let seg_count = chain.points.len() - 1;
                let mut min_d2 = f32::MAX;
                let mut best_t = 0.0f32;
                for s in 0..seg_count {
                    let a = Vec3::from_array(chain.points[s]);
                    let b = Vec3::from_array(chain.points[s + 1]);
                    let ab = b - a;
                    let len_sq = ab.length_squared();
                    let u = if len_sq > 1e-12 {
                        ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let proj = a + ab * u;
                    let d2 = p.distance_squared(proj);
                    if d2 < min_d2 {
                        min_d2 = d2;
                        best_t = (s as f32 + u) / seg_count as f32;
                    }
                }
                best.push((min_d2, g_idx as u32, best_t));
            }
            best.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            best.truncate(k);
            let mut binding = StrandSkinBinding::default();
            let mut sum_w = 0.0f32;
            for (slot, &(d2, g_idx, t)) in best.iter().enumerate() {
                let w = 1.0 / (d2.sqrt() + 1e-3);
                binding.guides[slot] = g_idx;
                binding.t[slot] = t;
                binding.weights[slot] = w;
                sum_w += w;
            }
            if sum_w > 0.0 {
                for w in &mut binding.weights {
                    *w /= sum_w;
                }
            } else {
                binding.weights[0] = 1.0;
            }
            binding
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod synthetic_abc {
    //! Minimal Ogawa Alembic (`.abc`) binary builder for hair groom tests.

    /// Build a valid Ogawa `.abc` buffer containing an `AbcGeom_Curves_v2`
    /// hierarchy with `nVertices`, `P`, optional `widths`, `groom_guide`,
    /// `groom_root_uv`, `groom_flow`, and `groom_group_id`.
    pub struct OgawaGroomBuilder {
        pub curve_vertices: Vec<i32>,
        pub positions: Vec<[f32; 3]>,
        pub widths_cm: Vec<f32>,
        pub guides: Vec<i32>,
        pub has_root_uv: bool,
        pub has_flow: bool,
        pub has_group_id: bool,
    }

    fn write_data(buf: &mut Vec<u8>, payload: &[u8]) -> u64 {
        let off = buf.len() as u64;
        buf.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        buf.extend_from_slice(payload);
        off | (1u64 << 63)
    }

    fn write_group(buf: &mut Vec<u8>, children: &[u64]) -> u64 {
        let off = buf.len() as u64;
        buf.extend_from_slice(&(children.len() as u64).to_le_bytes());
        for &c in children {
            buf.extend_from_slice(&c.to_le_bytes());
        }
        off
    }

    impl OgawaGroomBuilder {
        pub fn encode(&self) -> Vec<u8> {
            let mut buf = Vec::new();
            // 16-byte Ogawa header: magic, frozen, version [0,1], root offset placeholder.
            buf.extend_from_slice(b"Ogawa");
            buf.push(0xFF);
            buf.extend_from_slice(&[0x00, 0x01]);
            buf.extend_from_slice(&0u64.to_le_bytes());

            let schema_data = write_data(&mut buf, b"schema=AbcGeom_Curves_v2;groom_curve");
            let mut prop_groups = Vec::new();

            if !self.curve_vertices.is_empty() {
                let mut raw = Vec::with_capacity(self.curve_vertices.len() * 4);
                for &v in &self.curve_vertices {
                    raw.extend_from_slice(&v.to_le_bytes());
                }
                let k = write_data(&mut buf, b"nVertices");
                let v = write_data(&mut buf, &raw);
                prop_groups.push(write_group(&mut buf, &[k, v]));
            }
            if !self.positions.is_empty() {
                let mut raw = Vec::with_capacity(self.positions.len() * 12);
                for p in &self.positions {
                    for c in p {
                        raw.extend_from_slice(&c.to_le_bytes());
                    }
                }
                let k = write_data(&mut buf, b"P");
                let v = write_data(&mut buf, &raw);
                prop_groups.push(write_group(&mut buf, &[k, v]));
            }
            if !self.widths_cm.is_empty() {
                let mut raw = Vec::with_capacity(self.widths_cm.len() * 4);
                for &w in &self.widths_cm {
                    raw.extend_from_slice(&w.to_le_bytes());
                }
                let k = write_data(&mut buf, b"groom_width");
                let v = write_data(&mut buf, &raw);
                prop_groups.push(write_group(&mut buf, &[k, v]));
            }
            if !self.guides.is_empty() {
                let mut raw = Vec::with_capacity(self.guides.len() * 4);
                for &g in &self.guides {
                    raw.extend_from_slice(&g.to_le_bytes());
                }
                let k = write_data(&mut buf, b"groom_guide");
                let v = write_data(&mut buf, &raw);
                prop_groups.push(write_group(&mut buf, &[k, v]));
            }
            if self.has_root_uv {
                let k = write_data(&mut buf, b"groom_root_uv");
                let v = write_data(&mut buf, &[0u8; 8]);
                prop_groups.push(write_group(&mut buf, &[k, v]));
            }
            if self.has_flow {
                let k = write_data(&mut buf, b"groom_flow");
                let v = write_data(&mut buf, &[0u8; 12]);
                prop_groups.push(write_group(&mut buf, &[k, v]));
            }
            if self.has_group_id {
                let k = write_data(&mut buf, b"groom_group_id");
                let v = write_data(&mut buf, &0i32.to_le_bytes());
                prop_groups.push(write_group(&mut buf, &[k, v]));
            }

            let mut root_children = vec![schema_data];
            root_children.extend(prop_groups);
            let root_off = write_group(&mut buf, &root_children);
            buf[8..16].copy_from_slice(&root_off.to_le_bytes());
            buf
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_ogawa_groom() -> Vec<u8> {
        let mut positions = Vec::new();
        for c in 0..4 {
            let x = c as f32 * 2.0;
            for step in 0..3 {
                positions.push([x, 10.0 - step as f32 * 3.0, 170.0]);
            }
        }
        synthetic_abc::OgawaGroomBuilder {
            curve_vertices: vec![3, 3, 3, 3],
            positions,
            widths_cm: vec![0.008, 0.010, 0.012, 0.009],
            guides: vec![1, 0, 1, 0],
            has_root_uv: true,
            has_flow: true,
            has_group_id: true,
        }
        .encode()
    }

    #[test]
    fn alembic_ogawa_hdf5_and_placeholder_inspection_is_bounded_and_accurate() {
        let ogawa = sample_ogawa_groom();
        let info = inspect_alembic("Aria/Grooms/Hair_S_Bob.abc", &ogawa);
        assert_eq!(info.container, "ogawa");
        assert!(info.valid_header);
        assert_eq!(info.curve_count, 4);
        assert_eq!(info.control_points, 12);
        assert_eq!(info.guide_count, 2);
        assert_eq!(info.guide_roots.len(), 4);
        assert_eq!(info.guide_roots[0], [0.0, 10.0, 170.0]);
        assert_eq!(info.guide_roots[3], [6.0, 10.0, 170.0]);
        assert_eq!(info.min_width_mm, Some(0.08));
        assert_eq!(info.max_width_mm, Some(0.12));
        assert!(info.has_width && info.has_flow && info.has_root_uv && info.has_guide_flags && info.has_group_id);
        assert!(info.detected_attributes.contains(&"AbcGeom_Curves".to_string()));
        assert!(info.issues.is_empty(), "{:?}", info.issues);

        // HDF5 container is detected honestly without claiming curve decoding.
        let mut hdf5 = HDF5_MAGIC.to_vec();
        hdf5.extend_from_slice(b"AbcGeom_Curves groom_width groom_root_uv");
        let h_info = inspect_alembic("Legacy/Hair.abc", &hdf5);
        assert_eq!(h_info.container, "hdf5");
        assert!(h_info.valid_header);
        assert!(h_info.has_width && h_info.has_root_uv);
        assert!(!h_info.issues.is_empty());

        // Placeholder bytes degrade cleanly.
        let p_info = inspect_alembic("Aria/Grooms/Placeholder.abc", b"synthetic strand groom");
        assert_eq!(p_info.container, "placeholder");
        assert!(!p_info.valid_header);
        assert_eq!(p_info.curve_count, 0);

        // Cyclic Ogawa header never loops or panics.
        let mut cyclic = b"Ogawa\xff\x00\x01".to_vec();
        cyclic.extend_from_slice(&16u64.to_le_bytes()); // root at 16
        cyclic.extend_from_slice(&1u64.to_le_bytes()); // 1 child
        cyclic.extend_from_slice(&16u64.to_le_bytes()); // points back to 16!
        let c_info = inspect_alembic("bad.abc", &cyclic);
        assert!(c_info.issues.iter().any(|i| i.contains("cyclic")));
    }

    #[test]
    fn groom_report_links_alembic_to_fallback_cards_and_computes_readiness() {
        let mut card = RawPiece::default();
        for row in 0..=2 {
            for col in 0..=1 {
                let p = Vec3::new(col as f32 * 0.05, 1.7 - row as f32 * 0.1, 0.);
                card.vertices.push(ModelVertex::new(p, Vec3::Z, Vec2::new(col as f32, row as f32 / 2.)));
            }
        }
        card.indices = vec![0, 2, 1, 1, 2, 3, 2, 4, 3, 3, 4, 5];
        card.material.cutoff = 0.5;

        let link = inspect_card_piece(
            &card,
            1.0,
            &Setting::default(),
            "Hair_S_Bob_CardsMesh_Group0_LOD0",
            "MI_Hair_Cards",
            "hairCards",
            0,
        );
        assert_eq!(link.metadata.card_count, 1);
        assert!(link.metadata.estimated_curves >= 200);
        assert!(link.metadata.attributes.has_flow);
        assert_eq!(link.metadata.guide_roots.len(), 1);

        let ogawa = inspect_alembic("Aria/Grooms/Hair_S_Bob.abc", &sample_ogawa_groom());
        let (report, readiness) = build_groom_report(&[ogawa.clone()], &[link.clone()]);
        assert_eq!(readiness, GroomReadiness::ReadyFallbackCards);
        assert_eq!(report["readiness"], "ready-fallback-cards");
        assert_eq!(report["summary"]["totalCurves"], 4);
        assert_eq!(report["summary"]["linkedFallbackCards"], 1);
        assert_eq!(report["alembicGrooms"][0]["fallbackCards"]["linked"], true);
        assert_eq!(report["alembicGrooms"][0]["fallbackCards"]["mesh"], "Hair_S_Bob_CardsMesh_Group0_LOD0");

        // Without fallback cards, a valid Ogawa groom is metadata-only.
        let (meta_report, meta_readiness) = build_groom_report(&[ogawa], &[]);
        assert_eq!(meta_readiness, GroomReadiness::MetadataOnly);
        assert_eq!(meta_report["readiness"], "metadata-only");
        assert_eq!(meta_report["summary"]["unlinkedGrooms"], 1);

        // Cards without coverage map report missing-coverage.
        let mut bare_link = link;
        bare_link.has_coverage = false;
        let (_, bare_readiness) = build_groom_report(&[], &[bare_link]);
        assert_eq!(bare_readiness, GroomReadiness::MissingCoverage);
    }

    #[test]
    fn extract_alembic_guides_and_card_skinning_weights() {
        let ogawa = sample_ogawa_groom();
        let rig = extract_alembic_guides(&ogawa, 16, 0.01);
        // sample_ogawa_groom marks curves 0 and 2 with `groom_guide == 1`.
        assert_eq!(rig.chains.len(), 2);
        for chain in &rig.chains {
            assert!(chain.is_guide);
            assert_eq!(chain.points.len(), 3);
            assert_eq!(chain.rest_lengths.len(), 2);
            // 3 cm vertical spacing * 0.01 scale = 0.03 m.
            assert!((chain.rest_lengths[0] - 0.03).abs() < 1e-5);
            assert!((chain.rest_lengths[1] - 0.03).abs() < 1e-5);
        }

        // Card-metadata fallback produces valid guide chains and normalized vertex bindings.
        let mut card = RawPiece::default();
        for row in 0..=2 {
            for col in 0..=1 {
                let p = Vec3::new(col as f32 * 0.04, 1.7 - row as f32 * 0.08, 0.0);
                card.vertices.push(ModelVertex::new(
                    p,
                    Vec3::Z,
                    Vec2::new(col as f32, row as f32 / 2.0),
                ));
            }
        }
        card.indices = vec![0, 2, 1, 1, 2, 3, 2, 4, 3, 3, 4, 5];
        card.material.cutoff = 0.5;
        let link = inspect_card_piece(
            &card,
            1.0,
            &Setting::default(),
            "Hair_Bob_Cards",
            "MI_Hair",
            "hairCards",
            0,
        );
        let card_rig = guides_from_card_metadata(&link.metadata, 4);
        assert_eq!(card_rig.chains.len(), 1);
        assert_eq!(card_rig.chains[0].points.len(), 5);
        let bindings = bind_card_vertices_to_guides(&card.vertices, &card_rig, 4);
        assert_eq!(bindings.len(), card.vertices.len());
        for b in &bindings {
            let sum: f32 = b.weights.iter().sum();
            assert!((sum - 1.0).abs() < 1e-5, "weights must sum to 1: {b:?}");
            assert!((0.0..=1.0).contains(&b.t[0]));
        }

        // Lifted strand and segment ceilings align with art::visual::groom.
        let parsed = Setting::parse(&json!({"strands": 500_000, "segments": 128}))
            .unwrap()
            .unwrap();
        assert_eq!((parsed.strands, parsed.segments), (500_000, 128));
        let fine_rig = guides_from_card_metadata(&link.metadata, 64);
        assert_eq!(fine_rig.chains[0].points.len(), 65);
        assert_eq!(fine_rig.chains[0].rest_lengths.len(), 64);
    }
}
