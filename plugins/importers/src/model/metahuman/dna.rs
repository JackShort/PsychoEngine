//! Pure-Rust import-time MetaHuman `.dna` expression and wrinkle-map compiler.
//!
//! Reads Epic's big-endian binary `.dna` (v2.1 `SectionLookupTable` and v2.2+
//! tagged `IndexTable`) strictly within bounded memory limits and compiles its
//! `Descriptor`, `Definition`, and `Behavior` (`RawControls` conditionals +
//! `RawPSDMatrix`, `RawJoints` `RawJointGroup` matrices,
//! `RawBlendShapeChannels`, and `RawAnimatedMaps` wrinkle-map conditionals)
//! into PsychoEngine's deterministic [`world::visual::evaluator::ExpressionRule`]
//! table and wrinkle-map driver metadata.
//!
//! DNA geometry sections and ML deformer blocks remain skipped: PsychoEngine
//! renders cooked meshes from FBX/glTF and keeps runtime evaluation 100% pure
//! Rust with zero native C++ dependencies and zero Wasm bloat.
use super::*;
use world::visual::MORPH_LIMIT;
use world::visual::evaluator::{
    CombineOp, ExpressionCurve, ExpressionInput, ExpressionRule, JointDrive,
    MAX_EXPRESSION_DRIVES, MAX_EXPRESSION_INPUTS, MAX_EXPRESSION_RULES, MorphDrive,
};

pub(super) const MAX_DNA_BYTES: usize = 512 * 1024 * 1024;
pub(super) const MAX_DNA_FACIAL_JOINTS: usize = 1024;
pub(super) const MAX_ANIMATED_MAP_DRIVERS: usize = 2048;
const MAX_STRING_LEN: usize = 4096;
const MAX_SECTIONS: usize = 256;
const MAX_ITEMS: usize = 1_048_576;
const MAX_MATRIX_VALUES: usize = 32_000_000;
const MAX_JOINT_GROUPS: usize = 16_384;

/// True when `bytes` starts with the binary MetaHuman DNA file signature (`b"DNA"`).
/// Non-DNA placeholders (e.g. text notes with a `.dna` suffix) return `false`.
pub(super) fn is_dna_binary(bytes: &[u8]) -> bool {
    bytes.starts_with(b"DNA")
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}
impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }
    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.at)
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .at
            .checked_add(n)
            .filter(|&e| e <= self.bytes.len())
            .context("unexpected end of MetaHuman DNA file")?;
        let slice = &self.bytes[self.at..end];
        self.at = end;
        Ok(slice)
    }
    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn string(&mut self) -> Result<String> {
        let len = self.u32()? as usize;
        ensure!(len <= MAX_STRING_LEN, "DNA string exceeds {MAX_STRING_LEN} bytes");
        let raw = self.take(len)?;
        std::str::from_utf8(raw)
            .map(str::to_string)
            .context("invalid UTF-8 string in MetaHuman DNA file")
    }
    fn vec_u16(&mut self, max: usize) -> Result<Vec<u16>> {
        let len = self.u32()? as usize;
        ensure!(len <= max, "DNA u16 array length {len} exceeds budget {max}");
        let raw = self.take(len.checked_mul(2).context("DNA array overflow")?)?;
        let mut out = Vec::with_capacity(len);
        for chunk in raw.chunks_exact(2) {
            out.push(u16::from_be_bytes([chunk[0], chunk[1]]));
        }
        Ok(out)
    }
    fn vec_f32(&mut self, max: usize) -> Result<Vec<f32>> {
        let len = self.u32()? as usize;
        ensure!(len <= max, "DNA f32 array length {len} exceeds budget {max}");
        let raw = self.take(len.checked_mul(4).context("DNA array overflow")?)?;
        let mut out = Vec::with_capacity(len);
        for chunk in raw.chunks_exact(4) {
            let v = f32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            ensure!(v.is_finite(), "nonfinite float array entry in MetaHuman DNA file");
            out.push(v);
        }
        Ok(out)
    }
    fn vec_string(&mut self, max: usize) -> Result<Vec<String>> {
        let len = self.u32()? as usize;
        ensure!(len <= max, "DNA string list length {len} exceeds budget {max}");
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push(self.string()?);
        }
        Ok(out)
    }
    fn skip_lod_mapping(&mut self) -> Result<()> {
        let _lods = self.vec_u16(MAX_ITEMS)?;
        let rows = self.u32()? as usize;
        ensure!(rows <= MAX_ITEMS, "DNA LOD mapping exceeds budget");
        for _ in 0..rows {
            let _ = self.vec_u16(MAX_ITEMS)?;
        }
        Ok(())
    }
}

struct Descriptor {
    name: String,
    /// `0` = centimetres, `1` = metres.
    translation_unit: u16,
    /// `0` = degrees, `1` = radians.
    rotation_unit: u16,
    lod_count: u16,
}

struct Definition {
    gui_controls: Vec<String>,
    raw_controls: Vec<String>,
    joints: Vec<String>,
    blend_shapes: Vec<String>,
    animated_maps: Vec<String>,
}

struct Conditionals {
    inputs: Vec<u16>,
    outputs: Vec<u16>,
    from: Vec<f32>,
    to: Vec<f32>,
    slope: Vec<f32>,
    cut: Vec<f32>,
}

struct PsdMatrix {
    rows: Vec<u16>,
    columns: Vec<u16>,
    values: Vec<f32>,
}

struct ControlsSection {
    psd_count: u16,
    conditionals: Conditionals,
    psds: PsdMatrix,
}

struct JointGroup {
    lods: Vec<u16>,
    inputs: Vec<u16>,
    outputs: Vec<u16>,
    values: Vec<f32>,
}

struct JointsSection {
    groups: Vec<JointGroup>,
}

struct BlendShapesSection {
    lods: Vec<u16>,
    inputs: Vec<u16>,
    outputs: Vec<u16>,
}

struct AnimatedMapsSection {
    lods: Vec<u16>,
    conditionals: Conditionals,
}

struct SectionSlices<'a> {
    generation: u16,
    version: u16,
    descriptor: &'a [u8],
    definition: &'a [u8],
    behavior: Option<&'a [u8]>,
    controls: Option<&'a [u8]>,
    joints: Option<&'a [u8]>,
    blend_shapes: Option<&'a [u8]>,
    animated_maps: Option<&'a [u8]>,
}

fn parse_sections(bytes: &[u8]) -> Result<SectionSlices<'_>> {
    ensure!(
        bytes.len() <= MAX_DNA_BYTES,
        "MetaHuman DNA file exceeds {MAX_DNA_BYTES} bytes"
    );
    ensure!(
        bytes.len() >= 11 && bytes.starts_with(b"DNA"),
        "truncated or invalid MetaHuman DNA header"
    );
    let mut r = Reader::new(bytes);
    let _sig = r.take(3)?;
    let generation = r.u16()?;
    let version = r.u16()?;
    ensure!(
        generation == 2 && (1..=8).contains(&version),
        "unsupported MetaHuman DNA version {generation}.{version} (expected 2.1..=2.8)"
    );
    if version == 1 {
        ensure!(
            bytes.len() >= 7 + 8 * 4 + 3 && &bytes[bytes.len() - 3..] == b"AND",
            "MetaHuman DNA v2.1 file is truncated or missing trailing AND marker"
        );
        let desc_off = r.u32()? as usize;
        let defn_off = r.u32()? as usize;
        let bhvr_off = r.u32()? as usize;
        let ctrl_off = r.u32()? as usize;
        let jnts_off = r.u32()? as usize;
        let blsh_off = r.u32()? as usize;
        let anmp_off = r.u32()? as usize;
        let geom_off = r.u32()? as usize;
        let end = bytes.len() - 3;
        let all_offsets = [desc_off, defn_off, bhvr_off, ctrl_off, jnts_off, blsh_off, anmp_off, geom_off, end];
        let next_after = |off: usize| -> usize {
            all_offsets
                .iter()
                .copied()
                .filter(|&o| o > off && o <= end)
                .min()
                .unwrap_or(end)
        };
        let slice_bounded = |off: usize, name: &str| -> Result<Option<&[u8]>> {
            if off == 0 {
                return Ok(None);
            }
            ensure!(
                off < end,
                "MetaHuman DNA section {name} offset {off} lies outside file"
            );
            Ok(Some(&bytes[off..next_after(off)]))
        };
        let slice_tail = |off: usize, name: &str| -> Result<Option<&[u8]>> {
            if off == 0 {
                return Ok(None);
            }
            ensure!(
                off < end,
                "MetaHuman DNA section {name} offset {off} lies outside file"
            );
            let limit = if geom_off > off && geom_off <= end { geom_off } else { end };
            Ok(Some(&bytes[off..limit]))
        };
        let descriptor = slice_bounded(desc_off, "descriptor")?
            .context("MetaHuman DNA v2.1 is missing descriptor section")?;
        let definition = slice_bounded(defn_off, "definition")?
            .context("MetaHuman DNA v2.1 is missing definition section")?;
        let behavior = slice_tail(bhvr_off, "behavior")?;
        let controls = slice_bounded(ctrl_off, "controls")?;
        let joints = slice_bounded(jnts_off, "joints")?;
        let blend_shapes = slice_bounded(blsh_off, "blendShapes")?;
        let animated_maps = slice_bounded(anmp_off, "animatedMaps")?;
        Ok(SectionSlices {
            generation,
            version,
            descriptor,
            definition,
            behavior,
            controls,
            joints,
            blend_shapes,
            animated_maps,
        })
    } else {
        let count = r.u32()? as usize;
        ensure!(
            count <= MAX_SECTIONS,
            "MetaHuman DNA index table lists {count} sections (limit {MAX_SECTIONS})"
        );
        let mut descriptor = None;
        let mut definition = None;
        let mut behavior = None;
        let mut controls = None;
        let mut joints = None;
        let mut blend_shapes = None;
        let mut animated_maps = None;
        for _ in 0..count {
            let tag = r.take(4)?;
            let _sec_gen = r.u16()?;
            let _sec_ver = r.u16()?;
            let offset = r.u32()? as usize;
            let size = r.u32()? as usize;
            let end = offset
                .checked_add(size)
                .filter(|&e| e <= bytes.len())
                .context("MetaHuman DNA index entry lies outside file")?;
            let slice = &bytes[offset..end];
            match tag {
                b"desc" => descriptor = Some(slice),
                b"defn" => definition = Some(slice),
                b"bhvr" => behavior = Some(slice),
                b"ctrl" => controls = Some(slice),
                b"jnts" => joints = Some(slice),
                b"blsh" => blend_shapes = Some(slice),
                b"anmp" => animated_maps = Some(slice),
                _ => {}
            }
        }
        Ok(SectionSlices {
            generation,
            version,
            descriptor: descriptor.context("MetaHuman DNA is missing desc section")?,
            definition: definition.context("MetaHuman DNA is missing defn section")?,
            behavior,
            controls,
            joints,
            blend_shapes,
            animated_maps,
        })
    }
}

fn read_descriptor(bytes: &[u8]) -> Result<Descriptor> {
    let mut r = Reader::new(bytes);
    let name = r.string()?;
    let _archetype = r.u16()?;
    let _gender = r.u16()?;
    let _age = r.u16()?;
    let meta_len = r.u32()? as usize;
    ensure!(meta_len <= MAX_ITEMS, "DNA descriptor metadata exceeds budget");
    for _ in 0..meta_len {
        let _k = r.string()?;
        let _v = r.string()?;
    }
    let translation_unit = r.u16()?;
    let rotation_unit = r.u16()?;
    ensure!(
        translation_unit <= 1 && rotation_unit <= 1,
        "unsupported MetaHuman DNA unit enum (translation={translation_unit}, rotation={rotation_unit})"
    );
    let _x_axis = r.u16()?;
    let _y_axis = r.u16()?;
    let _z_axis = r.u16()?;
    let lod_count = r.u16()?;
    let _max_lod = r.u16()?;
    let _complexity = r.string()?;
    let _db_name = r.string()?;
    Ok(Descriptor {
        name,
        translation_unit,
        rotation_unit,
        lod_count,
    })
}

fn read_definition(bytes: &[u8]) -> Result<Definition> {
    let mut r = Reader::new(bytes);
    r.skip_lod_mapping()?;
    let gui_controls = r.vec_string(MAX_ITEMS)?;
    let raw_controls = r.vec_string(MAX_ITEMS)?;
    let joints = r.vec_string(MAX_ITEMS)?;
    let blend_shapes = r.vec_string(MAX_ITEMS)?;
    let animated_maps = if r.remaining() >= 4 {
        r.vec_string(MAX_ITEMS)?
    } else {
        Vec::new()
    };
    Ok(Definition {
        gui_controls,
        raw_controls,
        joints,
        blend_shapes,
        animated_maps,
    })
}

fn read_conditionals_from(r: &mut Reader<'_>, context_label: &str) -> Result<Conditionals> {
    let inputs = r.vec_u16(MAX_ITEMS)?;
    let outputs = r.vec_u16(MAX_ITEMS)?;
    let from = r.vec_f32(MAX_ITEMS)?;
    let to = r.vec_f32(MAX_ITEMS)?;
    let slope = r.vec_f32(MAX_ITEMS)?;
    let cut = r.vec_f32(MAX_ITEMS)?;
    let n = inputs.len();
    ensure!(
        outputs.len() == n
            && from.len() == n
            && to.len() == n
            && slope.len() == n
            && cut.len() == n,
        "MetaHuman DNA {context_label} conditional table columns have mismatched lengths"
    );
    Ok(Conditionals {
        inputs,
        outputs,
        from,
        to,
        slope,
        cut,
    })
}

fn read_controls_from(r: &mut Reader<'_>) -> Result<ControlsSection> {
    let psd_count = r.u16()?;
    let conditionals = read_conditionals_from(r, "controls")?;
    let rows = r.vec_u16(MAX_ITEMS)?;
    let columns = r.vec_u16(MAX_ITEMS)?;
    let values = r.vec_f32(MAX_ITEMS)?;
    ensure!(
        rows.len() == columns.len() && rows.len() == values.len(),
        "MetaHuman DNA PSD matrix arrays have mismatched lengths"
    );
    Ok(ControlsSection {
        psd_count,
        conditionals,
        psds: PsdMatrix {
            rows,
            columns,
            values,
        },
    })
}

fn read_joints_from(r: &mut Reader<'_>) -> Result<JointsSection> {
    let _row_count = r.u32()?;
    let _col_count = r.u32()?;
    let group_count = r.u32()? as usize;
    ensure!(
        group_count <= MAX_JOINT_GROUPS,
        "MetaHuman DNA has {group_count} joint groups (limit {MAX_JOINT_GROUPS})"
    );
    let mut groups = Vec::with_capacity(group_count);
    let mut total_values = 0usize;
    for _ in 0..group_count {
        let lods = r.vec_u16(MAX_ITEMS)?;
        let inputs = r.vec_u16(MAX_ITEMS)?;
        let outputs = r.vec_u16(MAX_ITEMS)?;
        let expected = outputs
            .len()
            .checked_mul(inputs.len())
            .context("MetaHuman DNA joint group matrix size overflow")?;
        total_values = total_values.saturating_add(expected);
        ensure!(
            total_values <= MAX_MATRIX_VALUES,
            "MetaHuman DNA joint behavior matrices exceed {MAX_MATRIX_VALUES} values"
        );
        let values = r.vec_f32(MAX_MATRIX_VALUES)?;
        ensure!(
            values.len() == expected,
            "MetaHuman DNA joint group has {} values, expected {expected}",
            values.len()
        );
        let _joint_indices = r.vec_u16(MAX_ITEMS)?;
        groups.push(JointGroup {
            lods,
            inputs,
            outputs,
            values,
        });
    }
    Ok(JointsSection { groups })
}

fn read_blend_shapes_from(r: &mut Reader<'_>) -> Result<BlendShapesSection> {
    let lods = r.vec_u16(MAX_ITEMS)?;
    let inputs = r.vec_u16(MAX_ITEMS)?;
    let outputs = r.vec_u16(MAX_ITEMS)?;
    ensure!(
        inputs.len() == outputs.len(),
        "MetaHuman DNA blend shape channel inputs and outputs have mismatched lengths"
    );
    Ok(BlendShapesSection {
        lods,
        inputs,
        outputs,
    })
}

fn read_animated_maps_from(r: &mut Reader<'_>) -> Result<AnimatedMapsSection> {
    let lods = r.vec_u16(MAX_ITEMS)?;
    let conditionals = read_conditionals_from(r, "animatedMaps")?;
    Ok(AnimatedMapsSection { lods, conditionals })
}

/// Deterministic wrinkle-map driver compiled from `.dna` `RawAnimatedMaps`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct AnimatedMapDriver {
    pub channel: String,
    pub map_slot: String,
    /// Target PsychoEngine skin wrinkle region (`0..4`).
    pub region: u8,
    /// `+1.0` for stretch wrinkle response, `-1.0` for compress wrinkle response.
    pub sign: f32,
    /// Normalized raw control driver names (1 for direct raw control, 2+ for PSD combo).
    pub inputs: Vec<String>,
    pub from: f32,
    pub to: f32,
    pub slope: f32,
    pub cut: f32,
    /// Peak animated map mask weight at full driver activation (`0..=1`).
    pub weight: f32,
}

fn classify_animated_map(channel: &str) -> (String, u8, f32) {
    let tokens = names::words(channel);
    let joined = tokens.concat();
    let map_slot = if tokens.iter().any(|w| w == "wm1") || joined.contains("wm1") {
        "wm1"
    } else if tokens.iter().any(|w| w == "wm2") || joined.contains("wm2") {
        "wm2"
    } else if tokens.iter().any(|w| w == "wm3") || joined.contains("wm3") {
        "wm3"
    } else if tokens.iter().any(|w| w == "cm1") || joined.contains("cm1") {
        "cm1"
    } else if tokens.iter().any(|w| w == "cm2") || joined.contains("cm2") {
        "cm2"
    } else if tokens.iter().any(|w| w == "cm3") || joined.contains("cm3") {
        "cm3"
    } else if tokens.iter().any(|w| w == "stretched" || w == "stretch") {
        "stretched"
    } else if tokens.iter().any(|w| w == "compressed" || w == "compress") {
        "compressed"
    } else {
        "wrinkle"
    };

    // Map facial anatomical zones deterministically onto PsychoEngine's 4 skin wrinkle regions:
    // 0: brow / forehead / glabella
    // 1: eye / squint / eyelid / crow's feet
    // 2: nose / cheek / nasolabial / sneer
    // 3: mouth / lip / chin / jaw / neck
    let region: u8 = if joined.contains("brow")
        || joined.contains("forehead")
        || joined.contains("glabella")
    {
        0
    } else if joined.contains("eye") || joined.contains("squint") || joined.contains("blink") {
        1
    } else if joined.contains("nose")
        || joined.contains("cheek")
        || joined.contains("nasolabial")
        || joined.contains("sneer")
    {
        2
    } else if joined.contains("mouth")
        || joined.contains("lip")
        || joined.contains("smile")
        || joined.contains("frown")
        || joined.contains("chin")
        || joined.contains("jaw")
        || joined.contains("neck")
        || joined.contains("pucker")
        || joined.contains("funnel")
    {
        3
    } else {
        match map_slot {
            "wm1" | "cm1" => 0,
            "wm2" | "cm2" => 1,
            "wm3" | "cm3" => 2,
            _ => 3,
        }
    };

    let sign = if joined.contains("stretch")
        || joined.contains("raise")
        || joined.contains("wide")
        || joined.contains("open")
        || joined.contains("puff")
    {
        1.0
    } else {
        -1.0
    };
    (map_slot.to_string(), region, sign)
}

fn normalize_control_name(raw: &str) -> String {
    match face::classify(raw) {
        face::Shape::Arkit(standard) => standard.to_string(),
        _ => raw.trim().to_string(),
    }
}

#[derive(Clone)]
pub(super) struct CompiledDna {
    pub path: String,
    pub version: String,
    pub character: String,
    pub lod_count: u16,
    pub gui_controls: usize,
    pub raw_controls: usize,
    pub psd_count: usize,
    pub conditionals: Vec<ExpressionRule>,
    pub raw_rules: Vec<ExpressionRule>,
    pub psd_rules: Vec<ExpressionRule>,
    pub referenced_shapes: BTreeSet<String>,
    pub referenced_joints: BTreeSet<String>,
    pub animated_map_channels: Vec<String>,
    pub animated_map_drivers: Vec<AnimatedMapDriver>,
}

/// Result of binding one compiled `.dna` against a cooked [`Rig`].
pub(super) struct BoundDna {
    pub rules: Vec<ExpressionRule>,
    pub wrinkle_weights: BTreeMap<String, [f32; 4]>,
    pub summary: Value,
}

impl CompiledDna {
    /// Parse a binary MetaHuman `.dna` buffer and compile its behavior into
    /// deterministic expression rules, keeping zero C++ dependencies.
    pub(super) fn compile(path: &str, bytes: &[u8]) -> Result<Self> {
        let sections = parse_sections(bytes)?;
        let desc = read_descriptor(sections.descriptor)?;
        let defn = read_definition(sections.definition)?;

        // Behavior sections may live at independent offsets (v2.1 / v2.2+ tagged)
        // or sequentially inside `bhvr`.
        let (controls, joints, blend_shapes, animated_maps) = if sections.controls.is_some()
            || sections.joints.is_some()
            || sections.blend_shapes.is_some()
            || sections.animated_maps.is_some()
        {
            let ctrl = sections
                .controls
                .map(|s| read_controls_from(&mut Reader::new(s)))
                .transpose()?;
            let jnts = sections
                .joints
                .map(|s| read_joints_from(&mut Reader::new(s)))
                .transpose()?;
            let blsh = sections
                .blend_shapes
                .map(|s| read_blend_shapes_from(&mut Reader::new(s)))
                .transpose()?;
            let anmp = sections
                .animated_maps
                .map(|s| read_animated_maps_from(&mut Reader::new(s)))
                .transpose()?;
            (ctrl, jnts, blsh, anmp)
        } else if let Some(bhvr) = sections.behavior {
            let mut r = Reader::new(bhvr);
            let ctrl = (r.remaining() > 0)
                .then(|| read_controls_from(&mut r))
                .transpose()?;
            let jnts = (r.remaining() > 0)
                .then(|| read_joints_from(&mut r))
                .transpose()?;
            let blsh = (r.remaining() > 0)
                .then(|| read_blend_shapes_from(&mut r))
                .transpose()?;
            let anmp = (r.remaining() > 0)
                .then(|| read_animated_maps_from(&mut r))
                .transpose()?;
            (ctrl, jnts, blsh, anmp)
        } else {
            (None, None, None, None)
        };

        let raw_names: Vec<String> = defn
            .raw_controls
            .iter()
            .map(|n| normalize_control_name(n))
            .collect();
        let raw_count = raw_names.len();

        // Collect per-input morph drives from RawBlendShapeChannels (LOD 0).
        let mut morph_by_input: BTreeMap<u16, Vec<MorphDrive>> = BTreeMap::new();
        let mut referenced_shapes = BTreeSet::new();
        if let Some(blsh) = &blend_shapes {
            let active = blsh
                .lods
                .first()
                .map_or(blsh.inputs.len(), |&n| (n as usize).min(blsh.inputs.len()));
            for (&inp, &out_idx) in blsh.inputs[..active].iter().zip(&blsh.outputs[..active]) {
                let Some(shape) = defn.blend_shapes.get(out_idx as usize) else {
                    continue;
                };
                if shape.trim().is_empty() {
                    continue;
                }
                referenced_shapes.insert(shape.clone());
                let row = morph_by_input.entry(inp).or_default();
                if !row.iter().any(|m| m.target == *shape) {
                    row.push(MorphDrive {
                        node: None,
                        target: shape.clone(),
                        weight: 1.,
                        additive: true,
                    });
                }
            }
        }

        // Collect per-input arc-preserving joint drives from RawJoints (LOD 0).
        // RigLogic stores 9 attributes per joint: tx, ty, tz, rx, ry, rz, sx, sy, sz.
        let t_scale = if desc.translation_unit == 0 { 0.01f32 } else { 1.0f32 };
        let r_scale = if desc.rotation_unit == 0 {
            std::f32::consts::PI / 180.0
        } else {
            1.0
        };
        let mut joint_accum: BTreeMap<(u16, usize), [f32; 9]> = BTreeMap::new();
        if let Some(jnts) = &joints {
            for group in &jnts.groups {
                let cols = group.inputs.len();
                if cols == 0 {
                    continue;
                }
                let active_rows = group
                    .lods
                    .first()
                    .map_or(group.outputs.len(), |&n| (n as usize).min(group.outputs.len()));
                for r_idx in 0..active_rows {
                    let attr_id = group.outputs[r_idx] as usize;
                    let joint_idx = attr_id / 9;
                    let attr = attr_id % 9;
                    if joint_idx >= defn.joints.len() {
                        continue;
                    }
                    let row_start = r_idx * cols;
                    for (c_idx, &inp) in group.inputs.iter().enumerate() {
                        let v = group.values[row_start + c_idx];
                        if v.abs() > 1e-7 {
                            let slot = joint_accum.entry((inp, joint_idx)).or_insert([0.; 9]);
                            slot[attr] += v;
                        }
                    }
                }
            }
        }
        let mut joint_by_input: BTreeMap<u16, Vec<JointDrive>> = BTreeMap::new();
        let mut referenced_joints = BTreeSet::new();
        for ((inp, joint_idx), d) in joint_accum {
            let joint_name = &defn.joints[joint_idx];
            if joint_name.trim().is_empty() {
                continue;
            }
            let translation = [d[0] * t_scale, d[1] * t_scale, d[2] * t_scale];
            let rx = d[3] * r_scale;
            let ry = d[4] * r_scale;
            let rz = d[5] * r_scale;
            let q = (Quat::from_rotation_z(rz)
                * Quat::from_rotation_y(ry)
                * Quat::from_rotation_x(rx))
            .normalize();
            let scale = [d[6], d[7], d[8]];
            let moved_t = translation.iter().any(|x| x.abs() > 1e-6);
            let moved_r = q.angle_between(Quat::IDENTITY) > 1e-5;
            let moved_s = scale.iter().any(|x| x.abs() > 1e-6);
            if !moved_t && !moved_r && !moved_s {
                continue;
            }
            if !translation.iter().all(|x| x.is_finite() && x.abs() <= 1000.)
                || !scale.iter().all(|x| x.is_finite() && x.abs() <= 100.)
                || !q.is_finite()
            {
                continue;
            }
            referenced_joints.insert(joint_name.clone());
            joint_by_input.entry(inp).or_default().push(JointDrive {
                node: joint_name.clone(),
                translation: if moved_t { translation } else { [0.; 3] },
                rotation: if moved_r { q.to_array() } else { [0., 0., 0., 1.] },
                scale: if moved_s { scale } else { [0.; 3] },
            });
        }

        // Compile GUI -> Raw conditional rules.
        let mut conditionals = Vec::new();
        let mut psd_terms: BTreeMap<u16, Vec<(u16, f32)>> = BTreeMap::new();
        let mut psd_count = 0usize;
        if let Some(ctrl) = &controls {
            psd_count = ctrl.psd_count as usize;
            let cond = &ctrl.conditionals;
            for i in 0..cond.inputs.len() {
                let Some(gui_raw) = defn.gui_controls.get(cond.inputs[i] as usize) else {
                    continue;
                };
                let Some(raw_name) = raw_names.get(cond.outputs[i] as usize) else {
                    continue;
                };
                let gui_name = gui_raw.trim();
                if gui_name.is_empty() || raw_name.is_empty() || gui_name == raw_name {
                    continue;
                }
                let from_v = cond.from[i];
                let to_v = cond.to[i];
                let slope = cond.slope[i];
                let cut = cond.cut[i];
                if slope.abs() <= 1e-7 || (to_v - from_v).abs() <= 1e-7 {
                    continue;
                }
                let y_from = slope * from_v + cut;
                let y_to = slope * to_v + cut;
                let (inp_from, inp_to, gain) = if slope > 0. {
                    (from_v, to_v, y_to.clamp(0., MORPH_LIMIT))
                } else {
                    (to_v, from_v, y_from.clamp(0., MORPH_LIMIT))
                };
                if gain <= 1e-6
                    || !(-MORPH_LIMIT..=MORPH_LIMIT).contains(&inp_from)
                    || !(-MORPH_LIMIT..=MORPH_LIMIT).contains(&inp_to)
                {
                    continue;
                }
                conditionals.push(ExpressionRule {
                    name: raw_name.clone(),
                    inputs: vec![ExpressionInput {
                        source: gui_name.to_string(),
                        from: inp_from,
                        to: inp_to,
                        curve: ExpressionCurve::Linear,
                    }],
                    combine: CombineOp::Multiply,
                    gain,
                    clamp: [0., gain.max(1.)],
                    morphs: vec![],
                    joints: vec![],
                });
            }
            for ((&row, &col), &val) in ctrl
                .psds
                .rows
                .iter()
                .zip(&ctrl.psds.columns)
                .zip(&ctrl.psds.values)
            {
                if (col as usize) < raw_count && val.abs() > 1e-7 {
                    psd_terms.entry(row).or_default().push((col, val));
                }
            }
        }

        // Compile direct raw control rules (0..raw_count).
        let mut raw_rules = Vec::new();
        for inp_idx in 0..raw_count {
            let key = inp_idx as u16;
            let morphs = morph_by_input.remove(&key).unwrap_or_default();
            let joints = joint_by_input.remove(&key).unwrap_or_default();
            if morphs.is_empty() && joints.is_empty() {
                continue;
            }
            let driver = &raw_names[inp_idx];
            if driver.is_empty() {
                continue;
            }
            raw_rules.push(ExpressionRule {
                name: format!("dna_raw_{driver}"),
                inputs: vec![ExpressionInput {
                    source: driver.clone(),
                    from: 0.,
                    to: 1.,
                    curve: ExpressionCurve::Linear,
                }],
                combine: CombineOp::Multiply,
                gain: 1.,
                clamp: [0., 1.],
                morphs,
                joints,
            });
        }

        // Compile AnimatedMaps conditional curves -> deterministic wrinkle map drivers (LOD 0).
        let mut animated_map_drivers = Vec::new();
        if let Some(anmp) = &animated_maps {
            let cond = &anmp.conditionals;
            let active = anmp
                .lods
                .first()
                .map_or(cond.inputs.len(), |&n| (n as usize).min(cond.inputs.len()));
            for i in 0..active {
                if animated_map_drivers.len() >= MAX_ANIMATED_MAP_DRIVERS {
                    break;
                }
                let out_idx = cond.outputs[i] as usize;
                let Some(channel_raw) = defn.animated_maps.get(out_idx) else {
                    continue;
                };
                let channel = channel_raw.trim();
                if channel.is_empty() {
                    continue;
                }
                let from_v = cond.from[i];
                let to_v = cond.to[i];
                let slope = cond.slope[i];
                let cut = cond.cut[i];
                if slope.abs() <= 1e-7 || (to_v - from_v).abs() <= 1e-7 {
                    continue;
                }
                let y_from = slope * from_v + cut;
                let y_to = slope * to_v + cut;
                let (inp_from, inp_to, peak) = if slope > 0. {
                    (from_v, to_v, y_to.clamp(0., 1.))
                } else {
                    (to_v, from_v, y_from.clamp(0., 1.))
                };
                if peak <= 1e-6 {
                    continue;
                }
                let inp_idx = cond.inputs[i];
                let (inputs, psd_gain) = if (inp_idx as usize) < raw_count {
                    let driver = &raw_names[inp_idx as usize];
                    if driver.is_empty() {
                        continue;
                    }
                    (vec![driver.clone()], 1.0f32)
                } else if let Some(terms) = psd_terms.get(&inp_idx) {
                    let mut list = Vec::new();
                    let mut g = 1.0f32;
                    for &(col, val) in terms.iter().take(MAX_EXPRESSION_INPUTS) {
                        let driver = &raw_names[col as usize];
                        if !driver.is_empty() {
                            list.push(driver.clone());
                            g *= val;
                        }
                    }
                    if list.is_empty() || !g.is_finite() || g.abs() <= 1e-7 {
                        continue;
                    }
                    (list, g.abs().clamp(0., 1.))
                } else {
                    continue;
                };
                let weight = (peak * psd_gain).clamp(0., 1.);
                if weight <= 1e-6 {
                    continue;
                }
                let (map_slot, region, sign) = classify_animated_map(channel);
                animated_map_drivers.push(AnimatedMapDriver {
                    channel: channel.to_string(),
                    map_slot,
                    region,
                    sign,
                    inputs,
                    from: inp_from,
                    to: inp_to,
                    slope,
                    cut,
                    weight,
                });
            }
        }

        // Compile PSD combination / corrective rules (raw_count..).
        let mut psd_rules = Vec::new();
        for (row_idx, terms) in psd_terms {
            let morphs = morph_by_input.remove(&row_idx).unwrap_or_default();
            let joints = joint_by_input.remove(&row_idx).unwrap_or_default();
            if morphs.is_empty() && joints.is_empty() || terms.is_empty() {
                continue;
            }
            let mut inputs = Vec::new();
            let mut gain = 1.0f32;
            for (col, val) in terms.into_iter().take(MAX_EXPRESSION_INPUTS) {
                let driver = &raw_names[col as usize];
                if driver.is_empty() {
                    continue;
                }
                inputs.push(ExpressionInput {
                    source: driver.clone(),
                    from: 0.,
                    to: 1.,
                    curve: ExpressionCurve::Linear,
                });
                gain *= val;
            }
            if inputs.is_empty() || !(-MORPH_LIMIT..=MORPH_LIMIT).contains(&gain) || gain.abs() <= 1e-7 {
                continue;
            }
            let clamp = if gain >= 0. {
                [0., gain.min(MORPH_LIMIT)]
            } else {
                [gain.max(-MORPH_LIMIT), 0.]
            };
            psd_rules.push(ExpressionRule {
                name: format!("dna_psd_{row_idx}"),
                inputs,
                combine: CombineOp::Multiply,
                gain,
                clamp,
                morphs,
                joints,
            });
        }

        Ok(Self {
            path: path.to_string(),
            version: format!("{}.{}", sections.generation, sections.version),
            character: desc.name,
            lod_count: desc.lod_count,
            gui_controls: defn.gui_controls.len(),
            raw_controls: raw_count,
            psd_count: psd_count.max(psd_rules.len()),
            conditionals,
            raw_rules,
            psd_rules,
            referenced_shapes,
            referenced_joints,
            animated_map_channels: defn.animated_maps,
            animated_map_drivers,
        })
    }

    /// Bind compiled DNA rules and wrinkle-map drivers against the cooked `Rig`,
    /// keeping only drives targeting present morph shapes or surviving joints
    /// and capping within `MAX_EXPRESSION_RULES`.
    pub(super) fn bind(&self, rig: &Rig, wrinkle_slots: Option<&textures::WrinkleSlots>) -> Result<BoundDna> {
        let mut target_nodes: BTreeMap<String, Option<String>> = BTreeMap::new();
        for (&node_idx, list) in &rig.morphs {
            let label = &rig.nodes[node_idx].name;
            let unique_name = (!label.is_empty() && rig.node_index(label) == Some(node_idx))
                .then(|| label.clone());
            for t in list {
                target_nodes
                    .entry(t.name.clone())
                    .and_modify(|prev| {
                        // Multiple nodes share this target name: use wildcard `None`.
                        *prev = None;
                    })
                    .or_insert_with(|| unique_name.clone());
            }
        }
        let bind_rule = |rule: &ExpressionRule| -> Option<ExpressionRule> {
            let mut morphs = Vec::new();
            for m in &rule.morphs {
                if let Some(node) = target_nodes.get(&m.target) {
                    if morphs.len() < MAX_EXPRESSION_DRIVES {
                        morphs.push(MorphDrive {
                            node: node.clone(),
                            target: m.target.clone(),
                            weight: m.weight,
                            additive: m.additive,
                        });
                    }
                }
            }
            let mut joints = Vec::new();
            for j in &rule.joints {
                if rig
                    .node_index(&j.node)
                    .is_some_and(|i| rig.nodes[i].matrix.is_none())
                {
                    if joints.len() < MAX_EXPRESSION_DRIVES {
                        joints.push(j.clone());
                    }
                }
            }
            if morphs.is_empty() && joints.is_empty() {
                return None;
            }
            let mut out = rule.clone();
            out.morphs = morphs;
            out.joints = joints;
            out.validate().ok()?;
            Some(out)
        };

        let bound_psds: Vec<ExpressionRule> = self.psd_rules.iter().filter_map(bind_rule).collect();
        let bound_raws: Vec<ExpressionRule> = self.raw_rules.iter().filter_map(bind_rule).collect();

        // Keep only GUI conditionals that feed at least one active raw/PSD rule.
        let mut needed_inputs = BTreeSet::new();
        for rule in bound_psds.iter().chain(&bound_raws) {
            for inp in &rule.inputs {
                needed_inputs.insert(inp.source.clone());
            }
        }
        let bound_conds: Vec<ExpressionRule> = self
            .conditionals
            .iter()
            .filter(|c| needed_inputs.contains(&c.name))
            .filter_map(|c| {
                let mut out = c.clone();
                out.validate().ok()?;
                Some(out)
            })
            .collect();

        // Deterministic priority budget: conditionals (evaluated first so they feed
        // raw/PSD rules), then PSD correctives, then direct raw control rules.
        let mut final_rules = Vec::new();
        let mut kept_psds = 0usize;
        let mut kept_raws = 0usize;
        let mut kept_conds = 0usize;
        let mut active_morph_drives = 0usize;
        let mut active_joint_drives = 0usize;

        // Reserve slots for PSDs + direct raw rules first, then pull in their conditionals.
        let mut drivers = Vec::new();
        for rule in bound_psds {
            if drivers.len() < MAX_EXPRESSION_RULES {
                kept_psds += 1;
                drivers.push(rule);
            }
        }
        for rule in bound_raws {
            if drivers.len() < MAX_EXPRESSION_RULES {
                kept_raws += 1;
                drivers.push(rule);
            }
        }
        let cond_room = MAX_EXPRESSION_RULES.saturating_sub(drivers.len());
        for cond in bound_conds.into_iter().take(cond_room) {
            kept_conds += 1;
            final_rules.push(cond);
        }
        for rule in drivers {
            active_morph_drives += rule.morphs.len();
            active_joint_drives += rule.joints.len();
            final_rules.push(rule);
        }

        // Bind AnimatedMaps drivers to rig morph targets (and normalized ARKit aliases)
        // to compute PsychoEngine's per-morph `[f32; 4]` wrinkle region weights.
        let mut rig_target_by_norm: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for list in rig.morphs.values() {
            for t in list {
                let norm = normalize_control_name(&t.name);
                let bucket = rig_target_by_norm.entry(norm).or_default();
                if !bucket.contains(&t.name) {
                    bucket.push(t.name.clone());
                }
                if t.name != normalize_control_name(&t.name) {
                    let exact = rig_target_by_norm.entry(t.name.clone()).or_default();
                    if !exact.contains(&t.name) {
                        exact.push(t.name.clone());
                    }
                }
            }
        }
        let rule_names: BTreeSet<&str> = final_rules.iter().map(|r| r.name.as_str()).collect();
        let mut wrinkle_weights: BTreeMap<String, [f32; 4]> = BTreeMap::new();
        let mut bound_animated = 0usize;
        let mut animated_bindings = Vec::with_capacity(self.animated_map_drivers.len());
        let mut required_slots = BTreeSet::new();
        for drv in &self.animated_map_drivers {
            required_slots.insert(drv.map_slot.clone());
            let mut matched_targets = Vec::new();
            for inp in &drv.inputs {
                if let Some(targets) = rig_target_by_norm.get(inp) {
                    for target in targets {
                        if !matched_targets.contains(target) {
                            matched_targets.push(target.clone());
                        }
                    }
                }
            }
            let active = !matched_targets.is_empty()
                || drv.inputs.iter().any(|i| rule_names.contains(i.as_str()));
            if active {
                bound_animated += 1;
            }
            // Direct single-input drivers project cleanly onto PsychoEngine's
            // per-morph 4-region signed wrinkle weights (`MorphTarget::wrinkle`).
            if drv.inputs.len() == 1 {
                let signed = (drv.sign * drv.weight).clamp(-1., 1.);
                for target in &matched_targets {
                    let slot = wrinkle_weights.entry(target.clone()).or_insert([0.; 4]);
                    let r = drv.region as usize;
                    if signed.abs() > slot[r].abs() {
                        slot[r] = signed;
                    }
                }
            }
            animated_bindings.push(json!({
                "channel": drv.channel,
                "mapSlot": drv.map_slot,
                "region": drv.region,
                "polarity": if drv.sign >= 0. { "stretch" } else { "compress" },
                "inputs": drv.inputs,
                "from": drv.from,
                "to": drv.to,
                "slope": drv.slope,
                "cut": drv.cut,
                "weight": (drv.weight as f64 * 1000.).round() / 1000.,
                "active": active,
                "matchedMorphs": matched_targets,
            }));
        }

        let texture_slots = wrinkle_slots
            .map(textures::WrinkleSlots::report_json)
            .unwrap_or_else(|| json!({"compressed": null, "stretched": null, "regions": null, "discoveredSlots": {}}));
        let animated_report = json!({
            "channels": self.animated_map_channels.len(),
            "drivers": self.animated_map_drivers.len(),
            "boundDrivers": bound_animated,
            "requiredSlots": required_slots,
            "textureSlots": texture_slots,
            "bindings": animated_bindings,
            "morphRegionWeights": wrinkle_weights,
        });

        let summary = json!({
            "path": self.path,
            "version": self.version,
            "character": self.character,
            "lodCount": self.lod_count,
            "guiControls": self.gui_controls,
            "rawControls": self.raw_controls,
            "psdCount": self.psd_count,
            "compiledRules": final_rules.len(),
            "conditionalRules": kept_conds,
            "rawRules": kept_raws,
            "psdRules": kept_psds,
            "morphDrives": active_morph_drives,
            "jointDrives": active_joint_drives,
            "animatedMaps": animated_report,
        });
        Ok(BoundDna {
            rules: final_rules,
            wrinkle_weights,
            summary,
        })
    }
}

#[cfg(test)]
pub(super) mod synthetic {
    /// Synthetic `.dna` binary builder for unit & integration tests (supports both v2.1 and v2.2).
    #[derive(Default)]
    pub struct Builder {
        pub name: String,
        pub translation_unit: u16,
        pub rotation_unit: u16,
        pub lod_count: u16,
        pub gui_controls: Vec<String>,
        pub raw_controls: Vec<String>,
        pub joints: Vec<String>,
        pub blend_shapes: Vec<String>,
        pub conditionals: Vec<(u16, u16, f32, f32, f32, f32)>,
        pub psd_count: u16,
        pub psds: Vec<(u16, u16, f32)>,
        /// `(inputs, outputs, values_row_major, joint_indices)`
        pub joint_groups: Vec<(Vec<u16>, Vec<u16>, Vec<f32>, Vec<u16>)>,
        /// `(input_idx, blend_shape_idx)`
        pub blend_channels: Vec<(u16, u16)>,
        /// Optional animated wrinkle map channel names (`Definition::animatedMapNames`).
        pub animated_maps: Vec<String>,
        /// Optional `RawAnimatedMaps` conditionals: `(input_idx, animated_map_idx, from, to, slope, cut)`.
        pub animated_map_conditionals: Vec<(u16, u16, f32, f32, f32, f32)>,
    }

    fn push_u16(out: &mut Vec<u8>, v: u16) {
        out.extend_from_slice(&v.to_be_bytes());
    }
    fn push_u32(out: &mut Vec<u8>, v: u32) {
        out.extend_from_slice(&v.to_be_bytes());
    }
    fn push_f32(out: &mut Vec<u8>, v: f32) {
        out.extend_from_slice(&v.to_be_bytes());
    }
    fn push_str(out: &mut Vec<u8>, s: &str) {
        push_u32(out, s.len() as u32);
        out.extend_from_slice(s.as_bytes());
    }
    fn push_vec_u16(out: &mut Vec<u8>, v: &[u16]) {
        push_u32(out, v.len() as u32);
        for &x in v {
            push_u16(out, x);
        }
    }
    fn push_vec_f32(out: &mut Vec<u8>, v: &[f32]) {
        push_u32(out, v.len() as u32);
        for &x in v {
            push_f32(out, x);
        }
    }
    fn push_vec_str(out: &mut Vec<u8>, v: &[String]) {
        push_u32(out, v.len() as u32);
        for s in v {
            push_str(out, s);
        }
    }

    impl Builder {
        fn encode_descriptor(&self) -> Vec<u8> {
            let mut b = Vec::new();
            push_str(&mut b, &self.name);
            push_u16(&mut b, 0); // archetype
            push_u16(&mut b, 0); // gender
            push_u16(&mut b, 25); // age
            push_u32(&mut b, 0); // metadata pairs
            push_u16(&mut b, self.translation_unit);
            push_u16(&mut b, self.rotation_unit);
            push_u16(&mut b, 0); // xAxis
            push_u16(&mut b, 2); // yAxis
            push_u16(&mut b, 4); // zAxis
            push_u16(&mut b, self.lod_count.max(1));
            push_u16(&mut b, 0); // maxLOD
            push_str(&mut b, "full");
            push_str(&mut b, "synthetic");
            b
        }

        fn encode_definition(&self) -> Vec<u8> {
            let mut b = Vec::new();
            // lodIndices: empty mapping
            push_vec_u16(&mut b, &[0]);
            push_u32(&mut b, 1);
            push_vec_u16(&mut b, &[0]);
            push_vec_str(&mut b, &self.gui_controls);
            push_vec_str(&mut b, &self.raw_controls);
            push_vec_str(&mut b, &self.joints);
            push_vec_str(&mut b, &self.blend_shapes);
            if !self.animated_maps.is_empty() {
                push_vec_str(&mut b, &self.animated_maps);
            }
            b
        }

        fn encode_controls(&self) -> Vec<u8> {
            let mut b = Vec::new();
            push_u16(&mut b, self.psd_count);
            let inputs: Vec<u16> = self.conditionals.iter().map(|c| c.0).collect();
            let outputs: Vec<u16> = self.conditionals.iter().map(|c| c.1).collect();
            let from: Vec<f32> = self.conditionals.iter().map(|c| c.2).collect();
            let to: Vec<f32> = self.conditionals.iter().map(|c| c.3).collect();
            let slope: Vec<f32> = self.conditionals.iter().map(|c| c.4).collect();
            let cut: Vec<f32> = self.conditionals.iter().map(|c| c.5).collect();
            push_vec_u16(&mut b, &inputs);
            push_vec_u16(&mut b, &outputs);
            push_vec_f32(&mut b, &from);
            push_vec_f32(&mut b, &to);
            push_vec_f32(&mut b, &slope);
            push_vec_f32(&mut b, &cut);
            let rows: Vec<u16> = self.psds.iter().map(|p| p.0).collect();
            let cols: Vec<u16> = self.psds.iter().map(|p| p.1).collect();
            let vals: Vec<f32> = self.psds.iter().map(|p| p.2).collect();
            push_vec_u16(&mut b, &rows);
            push_vec_u16(&mut b, &cols);
            push_vec_f32(&mut b, &vals);
            b
        }

        fn encode_joints(&self) -> Vec<u8> {
            let mut b = Vec::new();
            push_u32(&mut b, (self.joints.len() * 9) as u32);
            push_u32(&mut b, (self.raw_controls.len() + self.psd_count as usize) as u32);
            push_u32(&mut b, self.joint_groups.len() as u32);
            for (inputs, outputs, values, joint_indices) in &self.joint_groups {
                push_vec_u16(&mut b, &[outputs.len() as u16]);
                push_vec_u16(&mut b, inputs);
                push_vec_u16(&mut b, outputs);
                push_vec_f32(&mut b, values);
                push_vec_u16(&mut b, joint_indices);
            }
            b
        }

        fn encode_blend_shapes(&self) -> Vec<u8> {
            let mut b = Vec::new();
            push_vec_u16(&mut b, &[self.blend_channels.len() as u16]);
            let inputs: Vec<u16> = self.blend_channels.iter().map(|c| c.0).collect();
            let outputs: Vec<u16> = self.blend_channels.iter().map(|c| c.1).collect();
            push_vec_u16(&mut b, &inputs);
            push_vec_u16(&mut b, &outputs);
            b
        }

        fn encode_animated_maps(&self) -> Vec<u8> {
            let mut b = Vec::new();
            push_vec_u16(&mut b, &[self.animated_map_conditionals.len() as u16]);
            let inputs: Vec<u16> = self.animated_map_conditionals.iter().map(|c| c.0).collect();
            let outputs: Vec<u16> = self.animated_map_conditionals.iter().map(|c| c.1).collect();
            let from: Vec<f32> = self.animated_map_conditionals.iter().map(|c| c.2).collect();
            let to: Vec<f32> = self.animated_map_conditionals.iter().map(|c| c.3).collect();
            let slope: Vec<f32> = self.animated_map_conditionals.iter().map(|c| c.4).collect();
            let cut: Vec<f32> = self.animated_map_conditionals.iter().map(|c| c.5).collect();
            push_vec_u16(&mut b, &inputs);
            push_vec_u16(&mut b, &outputs);
            push_vec_f32(&mut b, &from);
            push_vec_f32(&mut b, &to);
            push_vec_f32(&mut b, &slope);
            push_vec_f32(&mut b, &cut);
            b
        }

        pub fn encode_v21(&self) -> Vec<u8> {
            let desc = self.encode_descriptor();
            let defn = self.encode_definition();
            let ctrl = self.encode_controls();
            let jnts = self.encode_joints();
            let blsh = self.encode_blend_shapes();
            let anmp = (!self.animated_map_conditionals.is_empty())
                .then(|| self.encode_animated_maps());

            let header_len = 3 + 2 + 2 + 8 * 4;
            let desc_off = header_len;
            let defn_off = desc_off + desc.len();
            let ctrl_off = defn_off + defn.len();
            let jnts_off = ctrl_off + ctrl.len();
            let blsh_off = jnts_off + jnts.len();
            let anmp_off = anmp.as_ref().map_or(0, |_| blsh_off + blsh.len());

            let mut out = Vec::new();
            out.extend_from_slice(b"DNA");
            push_u16(&mut out, 2);
            push_u16(&mut out, 1);
            push_u32(&mut out, desc_off as u32);
            push_u32(&mut out, defn_off as u32);
            push_u32(&mut out, ctrl_off as u32); // behavior
            push_u32(&mut out, ctrl_off as u32); // controls
            push_u32(&mut out, jnts_off as u32); // joints
            push_u32(&mut out, blsh_off as u32); // blendShapes
            push_u32(&mut out, anmp_off as u32); // animatedMaps
            push_u32(&mut out, 0); // geometry (skipped)
            out.extend_from_slice(&desc);
            out.extend_from_slice(&defn);
            out.extend_from_slice(&ctrl);
            out.extend_from_slice(&jnts);
            out.extend_from_slice(&blsh);
            if let Some(anmp) = &anmp {
                out.extend_from_slice(anmp);
            }
            out.extend_from_slice(b"AND");
            out
        }

        pub fn encode_v22(&self) -> Vec<u8> {
            let mut sections: Vec<(&[u8; 4], Vec<u8>)> = vec![
                (b"desc", self.encode_descriptor()),
                (b"defn", self.encode_definition()),
                (b"ctrl", self.encode_controls()),
                (b"jnts", self.encode_joints()),
                (b"blsh", self.encode_blend_shapes()),
            ];
            if !self.animated_map_conditionals.is_empty() {
                sections.push((b"anmp", self.encode_animated_maps()));
            }
            let header_len = 3 + 2 + 2 + 4 + sections.len() * (4 + 2 + 2 + 4 + 4);
            let mut out = Vec::new();
            out.extend_from_slice(b"DNA");
            push_u16(&mut out, 2);
            push_u16(&mut out, 2);
            push_u32(&mut out, sections.len() as u32);
            let mut cursor = header_len;
            for (tag, payload) in &sections {
                out.extend_from_slice(*tag);
                push_u16(&mut out, 2);
                push_u16(&mut out, 2);
                push_u32(&mut out, cursor as u32);
                push_u32(&mut out, payload.len() as u32);
                cursor += payload.len();
            }
            for (_, payload) in &sections {
                out.extend_from_slice(payload);
            }
            out
        }
    }
}
