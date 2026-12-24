//! Agent-authored modular characters. An assembly is a regular model stream:
//! socket nodes, remapped palettes and additive expressions already work in
//! every existing renderer, including replays, offline frames and previews.
use super::*;
use serde::{Deserialize, Serialize};

mod anatomy;
mod assemble;
mod controls;
mod fitting;
pub mod guide;
mod inspect_character;
mod materials;
mod outfit;
mod socket_clips;
pub use inspect_character::{cast, character};

const MAX_SLOTS: usize = 256;
const MAX_OPTIONS: usize = 512;
const MAX_SOCKETS: usize = 512;
const MAX_EXPRESSIONS: usize = 1024;
const MAX_METADATA: usize = 4 * 1024 * 1024;

fn identity() -> [f32; 4] {
    [0., 0., 0., 1.]
}
fn unit() -> [f32; 3] {
    [1.; 3]
}
fn tolerance() -> f32 {
    0.02
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Profile {
    roles: BTreeMap<String, String>,
    sockets: BTreeMap<String, SocketSpec>,
    expressions: BTreeMap<String, Vec<world::visual::MorphControl>>,
    actions: BTreeMap<String, String>,
    regions: BTreeMap<String, Vec<usize>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    materials: BTreeMap<String, materials::Paint>,
    measure_pieces: Option<Vec<usize>>,
    capsule: Option<Capsule>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Capsule {
    center: [f32; 3],
    radius: f32,
    half_height: f32,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SocketSpec {
    node: Option<String>,
    role: Option<String>,
    #[serde(default)]
    offset: [f32; 3],
    #[serde(default = "identity")]
    rotation: [f32; 4],
    #[serde(default)]
    accepts: Vec<String>,
}

/// A donor without a socket is an outfit with weights. Its palette is
/// retargeted into a skin already present in the reference character.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Part {
    asset: String,
    reference: Option<String>,
    socket: Option<String>,
    kind: Option<String>,
    pieces: Option<Vec<usize>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    material: Option<materials::Paint>,
    #[serde(default)]
    hide: Vec<String>,
    #[serde(default)]
    map: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if="BTreeMap::is_empty")]
    clips: BTreeMap<String, String>,
    #[serde(default)]
    fit: BTreeMap<String, [f32; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_crossing_triangles: Option<usize>,
    #[serde(default = "tolerance")]
    tolerance: f32,
    #[serde(default)]
    translation: [f32; 3],
    #[serde(default = "identity")]
    rotation: [f32; 4],
    #[serde(default = "unit")]
    scale: [f32; 3],
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Slot {
    options: Vec<Part>,
    #[serde(default)]
    optional: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mount {
    node: usize,
    parent: usize,
    accepts: Vec<String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Skeleton {
    reference: String,
    nodes: usize,
    roles: BTreeMap<String, usize>,
    ambiguous: Vec<String>,
    sockets: BTreeMap<String, Mount>,
    expressions: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    inactive_expressions: BTreeMap<String, String>,
    actions: BTreeMap<String, String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Measures {
    values: BTreeMap<String, f32>,
    bounds: [[f32; 3]; 2],
    sections: Value,
    capsule: Value,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Selected {
    choice: Part,
    digest: String,
    pieces: Vec<usize>,
    ignored_clips: usize,
    alignment: Value,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Character {
    version: u32,
    digest: String,
    body: String,
    body_digest: String,
    profile: Profile,
    skeleton: Skeleton,
    measurements: Measures,
    parts: BTreeMap<String, Selected>,
    // Original piece indices and their current output. A null is an
    // intentionally hidden source region, kept for later restoration.
    body_pieces: Vec<Option<usize>>,
}

fn record(asset: &Asset) -> Result<Option<Character>> {
    let Some(value) = asset.settings.get("character") else {
        return Ok(None);
    };
    if value.get("version") != Some(&json!(1))
        || asset.format != "model"
        || !asset.settings["inputs"].is_array()
    {
        return Ok(None);
    }
    let c: Character =
        serde_json::from_value(value.clone()).context("invalid character metadata")?;
    ensure!(
        c.version == 1 && asset.digest == c.digest,
        "character metadata does not match the model digest"
    );
    Ok(Some(c))
}

fn check_ids<'a>(ids: impl Iterator<Item = &'a String>) -> Result<()> {
    for s in ids {
        id(s)?;
    }
    Ok(())
}
fn rotation(x: [f32; 4]) -> Result<Quat> {
    let q = Quat::from_array(x);
    ensure!(
        q.is_finite() && (1e-6..=1e6).contains(&q.length_squared()),
        "invalid rotation quaternion"
    );
    Ok(q.normalize())
}
fn valid_set(list: &[usize], max: usize) -> bool {
    !list.is_empty()
        && list.len() <= max
        && list.iter().all(|&k| k < max)
        && list.iter().copied().collect::<BTreeSet<_>>().len() == list.len()
}
impl Profile {
    fn validate(&self, n: usize) -> Result<()> {
        ensure!(
            self.roles.len() <= 512
                && self.sockets.len() <= MAX_SOCKETS
                && self.expressions.len() <= MAX_EXPRESSIONS
                && self.actions.len() <= MAX_CLIPS
                && self.regions.len() <= 1024,
            "character profile exceeds role, socket, expression, action or region limits"
        );
        check_ids(
            self.roles
                .keys()
                .chain(self.sockets.keys())
                .chain(self.expressions.keys())
                .chain(self.actions.keys())
                .chain(self.regions.keys()),
        )?;
        if let Some(v) = &self.measure_pieces {
            ensure!(valid_set(v, n), "invalid measurePieces")
        }
        for (name, list) in &self.regions {
            ensure!(
                valid_set(list, n),
                "region {name} needs unique existing piece indices"
            )
        }
        let mut painted = BTreeSet::new();
        for (name, paint) in &self.materials {
            paint.validate()?;
            let pieces = self
                .regions
                .get(name)
                .with_context(|| format!("unknown material region {name}"))?;
            for &i in pieces {
                ensure!(
                    painted.insert(i),
                    "body piece {i} is assigned two materials"
                );
            }
        }
        Ok(())
    }
}

struct Plan {
    package: Package,
    character: Character,
    metadata: Value,
    inputs: Inputs,
    attempts: Vec<Value>,
    issues: Vec<Value>,
}
impl Plan {
    fn details(&self) -> Value {
        let c = &self.character;
        json!({"compatible":self.issues.is_empty(),"issues":self.issues,"choices":self.attempts,
          "body":c.body,"bodyDigest":c.body_digest,"proposedDigest":c.digest,
          "measurements":c.measurements,"skeleton":c.skeleton,
          "parts":c.parts.iter().map(|(name,s)|(name,json!({"asset":s.choice.asset,"pieces":s.pieces,"socket":s.choice.socket,
            "ignoredClips":s.ignored_clips,"alignment":s.alignment}))).collect::<BTreeMap<_,_>>()})
    }
}

pub fn assemble(root: &DiskPath, p: &mut Project, a: &Value) -> Result<Value> {
    let key = id(a.text("id")?)?;
    ensure!(
        !p.assets.contains_key(key),
        "choose a new character model ID. Replace a compatible stable ID with models.replace"
    );
    let draft = assemble::build(root, p, a.text("source")?, a)?;
    let details = draft.details();
    if !draft.issues.is_empty() {
        return fault(
            "incompatible_character",
            "Choose a compatible body and outfit or supply ordered fallback options",
            details,
        );
    }
    let mut result = publish(
        root,
        p,
        key,
        draft.inputs,
        draft.metadata,
        draft.package,
        a.flag("dryRun"),
    )?;
    result["character"] = details;
    Ok(result)
}
