//! `model.mesh`: lists of numbers in, an ordinary model asset out.
use super::{explain, levels, stash::Stash};
use anyhow::{Context, Result, ensure};
use engine::{
    assets,
    error::{self, Args, fault},
    store::{Db, Session},
};
use crate::kernel::{
    doc::Material,
    glb,
    mesh::{Joint, Piece, Raw, Set},
};
use pe_importers::model::pipeline;
use serde_json::{Map, Value, json};
use world::{Asset, Project};

/// The most triangles that one model may have.
const MOST: usize = 500_000;

pub fn mesh(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let mut out = db.edit(s, "model.mesh", a, |p| {
        let id = error::id(a.text("id")?)?;
        if p.assets.get(id).is_some_and(|old| old.settings.get(super::record::FIELD).is_some()) {
            return fault("recipe_model", &format!("`{id}` is built from a recipe, which this would replace."), json!({"fix":"Choose another id."}));
        }
        let Made { mut asset, mut bytes, set, mut notices } = make(p, s, a, id)?;
        let n = set.triangles();
        let mut out = json!({"id":id,"triangles":n,"vertices":set.vertices(),"materials":set.materials});
        let size = set.whole().bounds().map_or(0., |b| b.size().length());
        if let Some(wants) = a.get("levels").map(levels::wants).transpose()?.or_else(|| levels::plain(n, size)) {
            if let Some(made) = levels::apply(&asset, &bytes, &wants, &Default::default(), &Stash::of(&db.root))? {
                bytes = made.bytes;
                notices.extend(made.notices);
                out["levels"] = json!(made.rows);
                asset.settings[levels::LEVELS] = json!({"wants":wants,"rows":made.rows});
            }
        }
        asset.digest = world::digest(&bytes);
        asset.source = assets::source_name(&asset.digest, "model");
        asset.bytes = bytes.len();
        (out["digest"], out["bytes"]) = (json!(asset.digest), json!(asset.bytes));
        if !notices.is_empty() {
            out["notices"] = json!(notices);
        }
        let digest = asset.digest.clone();
        p.assets.insert(id.to_owned(), asset);
        assets::validate(p)?;
        if !a.flag("dryRun") {
            assets::persist(&db.root, &digest, &bytes)?;
        }
        Ok(out)
    })?;
    Ok(levels::lean(&mut out))
}

pub struct Made {
    pub asset: Asset,
    pub bytes: Vec<u8>,
    pub set: Set,
    pub notices: Vec<String>,
}
/// The asset that lists of numbers describe. Its digest is still open.
pub fn make(p: &Project, s: &Session, a: &Value, id: &str) -> Result<Made> {
    let (set, materials, notices) = read(a)?;
    let n = set.triangles();
    ensure!(n <= MOST, "the mesh has {n} triangles. A model may have {MOST}");
    let file = glb::write_set(&set, &materials, id).map_err(explain)?;
    let limit = p.budgets().assets.max_file_bytes;
    let mut settings = json!({"mergeStatic":false,"triangles":n,"coarseTriangles":n});
    let (bytes, report) = pipeline::import_local_with_limit("model.glb", &file, &settings, limit)?;
    settings["report"] = report;
    settings["importer"] = json!(2);
    let old = p.assets.get(id);
    let inherit = |key: &str, old: Option<&str>, other: &str| a.opt(key).or(old).unwrap_or(other).to_owned();
    let asset = Asset {
        source: String::new(),
        license: inherit("license", old.map(|v| v.license.as_str()), "Original work made for this project"),
        author: inherit("author", old.map(|v| v.author.as_str()), &s.actor),
        distribute: a.get("distribute").and_then(Value::as_bool).or(old.map(|v| v.distribute)).unwrap_or(true),
        digest: String::new(),
        format: "model".into(),
        bytes: 0,
        settings,
    };
    Ok(Made { asset, bytes, set, notices })
}

fn read(a: &Value) -> Result<(Set, Vec<Material>, Vec<String>)> {
    let mut notices = vec![];
    let mut set = Set::default();
    let list = match (a.get("mesh"), a.get("pieces")) {
        (Some(m), None) => vec![("mesh".to_owned(), m)],
        (None, Some(v)) => {
            let mut list = vec![];
            for (i, p) in v.as_array().context("pieces is a list of {name, mesh}")?.iter().enumerate() {
                let name = p.opt("name").map_or_else(|| format!("piece_{}", i + 1), str::to_owned);
                list.push((name, p.get("mesh").with_context(|| format!("pieces[{i}] needs a mesh"))?));
            }
            list
        }
        _ => return fault("mesh_required", "Give either mesh or pieces.", json!({"fix":"mesh: {positions: [0, 0, 0, 1, 0, 0, 0, 1, 0], triangles: [0, 1, 2]}"})),
    };
    for (name, value) in list {
        let mut raw = Raw::read(value).map_err(|e| explain(e.part(&name)))?;
        if raw.dropped > 0 {
            notices.push(format!("`{name}` had {} triangles without an area, which were left out.", raw.dropped));
        }
        if let Some(want) = a.opt("uv") {
            let Some(at) = raw.mesh.uvs.iter().position(|u| u.name == want) else {
                let known: Vec<&str> = raw.mesh.uvs.iter().map(|u| u.name.as_str()).collect();
                return fault("unknown_uvs", &format!("`{name}` has no set of texture coordinates `{want}`."), json!({"known":known,"fix":"Name one of these."}));
            };
            raw.mesh.uvs.swap(0, at);
            raw.mesh.tangents.clear();
        } else if raw.mesh.uvs.len() > 1 {
            notices.push(format!("`{name}` has {} sets of UVs. The asset keeps the first, `{}`.", raw.mesh.uvs.len(), raw.mesh.uvs[0].name));
        }
        set.pieces.push(Piece { name, place: Default::default(), mesh: raw.mesh });
    }
    let mut materials: Vec<Material> = vec![];
    for (i, m) in a["materials"].as_array().into_iter().flatten().enumerate() {
        materials.push(material(m).with_context(|| format!("materials[{i}]"))?);
    }
    let used = set.pieces.iter().flat_map(|p| p.mesh.materials.iter().copied().chain([0])).max().unwrap_or(0) as usize;
    if !materials.is_empty() && used >= materials.len() {
        return fault("unknown_material", &format!("A triangle has material {used}, but there are {}.", materials.len()), json!({"fix":"Materials count from 0, in the order of `materials`."}));
    }
    set.materials = (0..=used.max(materials.len().max(1) - 1)).map(|k| materials.get(k).map_or_else(|| format!("material_{k}"), |m| m.name.clone())).collect();
    for (i, j) in a["joints"].as_array().into_iter().flatten().enumerate() {
        let head: [f64; 3] = serde_json::from_value(j["head"].clone()).with_context(|| format!("joints[{i}].head is [x, y, z] in metres"))?;
        let parent = match &j["parent"] {
            Value::Null => None,
            v => {
                let at = v.as_u64().map(|n| n as usize).or_else(|| set.joints.iter().position(|o| Some(o.name.as_str()) == v.as_str()));
                Some(at.filter(|&p| p < i).with_context(|| format!("joints[{i}].parent must name a joint before it"))?)
            }
        };
        set.joints.push(Joint { name: j.opt("name").map_or_else(|| format!("joint_{i}"), str::to_owned), parent, head: head.into() });
    }
    let most = set.pieces.iter().flat_map(|p| p.mesh.joints.iter().zip(&p.mesh.weights)).flat_map(|(j, w)| (0..4).filter(|&k| w[k] > 0.).map(|k| j[k])).max();
    if let Some(most) = most.filter(|&m| m as usize >= set.joints.len()) {
        return fault("unknown_joint", &format!("A vertex follows joint {most}, but there are {}.", set.joints.len()), json!({"fix":"joints: [{name: \"hip\", head: [0, 1, 0]}, {name: \"knee\", parent: \"hip\", head: [0, 0.5, 0]}]"}));
    }
    Ok((set, materials, notices))
}
/// `{name, color, roughness, …}` as in a recipe.
fn material(v: &Value) -> Result<Material> {
    let mut whole = Map::new();
    let mut settings = v["settings"].as_object().cloned().unwrap_or_default();
    for (k, v) in v.as_object().context("a material is an object such as {name: \"steel\", color: \"#888\", metallic: 1}")? {
        if ["name", "preset", "shading", "anisotropy", "shared"].contains(&k.as_str()) {
            whole.insert(k.clone(), v.clone());
        } else if k != "settings" {
            settings.insert(k.clone(), v.clone());
        }
    }
    whole.insert("settings".into(), settings.into());
    let out: Material = serde_json::from_value(whole.into())?;
    ensure!(!out.name.is_empty(), "a material needs a name");
    out.check().map_err(explain)?;
    Ok(out)
}
