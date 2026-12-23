//! `pe-pcg` — Tier-1 compiled PsychoEngine procedural geometry, collision
//! fitting, terrain layers, interiors, and PCG authoring plugin.
//!
//! Registry-facing geometry operations. The headless authoring host emits
//! ordinary Visual and Body components, so a player needs no geometry tools.
use anyhow::{Context, Result, bail, ensure};
use engine::error::{Args, id};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use crate::geometry::{AuthoredSpace, Curve, Mesh, Sampling, Sweep};
use world::{Project, Terrain};

pub mod author;
mod collision;
mod examples;
pub mod r#gen;
pub use r#gen as geometry;
mod instances;
mod interior;
mod layers;
mod pcg;
mod recipes;

pub use examples::apply as example;
pub use layers::{after as terrain_after, before as terrain_before};
use recipes::{Product, Recipe};

/// Zero-sized plugin descriptor implementing `engine::plugin::AuthorPlugin`.
#[derive(Clone, Copy, Debug, Default)]
pub struct PcgPlugin;

/// Register `PcgPlugin` globally as an `engine::plugin::AuthorPlugin`.
pub fn register_author() {
    engine::plugin::register_global_author_plugin(PcgPlugin);
}

/// Register all `pe-pcg` plugin facets (`PcgPlugin`).
pub fn register_all() {
    register_author();
}

fn decode<T: DeserializeOwned>(v: &Value) -> Result<T> {
    Ok(serde_json::from_value(v.clone())?)
}
fn checked<T>(v: world::Result<T>) -> Result<T> {
    v.map_err(anyhow::Error::msg)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CurveInput {
    curve: Curve,
    #[serde(default)]
    sampling: Sampling,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Slice {
    #[serde(default)]
    level: usize,
    #[serde(default)]
    vertex_offset: usize,
    #[serde(default)]
    triangle_offset: usize,
    #[serde(default)]
    limit: Option<usize>,
}

fn buffers(mesh: &Mesh, slice: &Slice) -> Result<Value> {
    let n = mesh.positions.len();
    let t = mesh.indices.len() / 3;
    let (v, i) = (slice.vertex_offset, slice.triangle_offset);
    let limit = slice.limit.unwrap_or(1024);
    ensure!(
        v <= n && i <= t && (1..=4096).contains(&limit),
        "Invalid mesh window. Use vertexOffset, triangleOffset and limit 1–4096"
    );
    let x = (v + limit).min(n);
    let y = (i + limit).min(t);
    Ok(json!({
        "positions":mesh.positions[v..x],"normals":mesh.normals[v..x],"uv":mesh.uv[v..x],
        "indices":mesh.indices[i*3..y*3],"vertexOffset":v,"triangleOffset":i,
        "nextVertex":(x<n).then_some(x),"nextTriangle":(y<t).then_some(y),
    }))
}

fn mesh_report(product: &Product, a: &Value) -> Result<Value> {
    let mut report = product.summary()?;
    if let Some(window) = a.get("slice") {
        let slice: Slice = decode(window)?;
        let mesh = product
            .levels
            .get(slice.level)
            .context("Mesh LOD out of range")?;
        report["levels"][slice.level]["slice"] = buffers(mesh, &slice)?;
    } else if a.flag("buffers") {
        ensure!(
            product
                .levels
                .iter()
                .map(|m| m.positions.len())
                .sum::<usize>()
                <= 8000,
            "Use slice for a mesh larger than 8000 vertices"
        );
        for (level, mesh) in product.levels.iter().enumerate() {
            report["levels"][level]["mesh"] = json!(mesh);
        }
    }
    Ok(report)
}

fn evaluate(p: &Project, name: &str, item: &Value, args: &Value) -> Result<Value> {
    let t = p.game.terrain();
    match name {
        "geometry.random" => {
            let request: crate::geometry::RandomRequest = decode(item)?;
            Ok(json!(checked(request.draw())?))
        }
        "geometry.curve" => {
            let c: CurveInput = decode(item)?;
            let arc = checked(c.curve.prepare(t))?;
            let samples = checked(arc.samples(&c.sampling))?;
            Ok(json!({"length":arc.length(),"intervals":arc.intervals(),"samples":samples}))
        }
        "geometry.sweep" => {
            let input: Sweep = decode(item)?;
            mesh_report(&Product::sweep(&input, t)?, args)
        }
        "geometry.polygon" => {
            let input: crate::geometry::Polygon = decode(item)?;
            let result = checked(input.build(t))?;
            let mut report = json!({"area":result.area(),"regions":result.regions,"paths":result.paths,
                "collapsed":result.collapsed,"holes":result.regions.iter().map(|r|r.holes.len()).sum::<usize>()});
            if let Some(mesh) = result.mesh {
                report["levels"] = mesh_report(&Product::single(mesh), args)?["levels"].clone();
            }
            Ok(report)
        }
        "geometry.convex" | "geometry.compound" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct Input {
                shape: world::Shape,
                mass: Option<f32>,
                center_of_mass: Option<[f32; 3]>,
            }
            let input: Input = decode(item)?;
            let mass = input.mass.unwrap_or(1.);
            let pivot = input.center_of_mass.unwrap_or([0.; 3]);
            if name == "geometry.compound" {
                Ok(json!(checked(input.shape.compound_properties(mass, pivot))?))
            } else {
                Ok(json!(checked(input.shape.convex_properties(mass, pivot))?))
            }
        }
        "geometry.ragdoll" => {
            use world::physics::ragdoll::{Bone, Options, Ragdoll};
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Input {
                bones: Vec<Bone>,
                #[serde(default)]
                local: bool,
                #[serde(default)]
                options: Options,
                #[serde(default)]
                actor: Option<String>,
            }
            let input: Input = decode(item)?;
            ensure!(input.bones.len() <= 1024, "At most 1,024 bones");
            let bones = if input.local {
                checked(Bone::from_local(&input.bones))?
            } else {
                input.bones
            };
            let doll = checked(Ragdoll::assemble(&bones, &input.options))?;
            let mut out = json!(doll);
            if let Some(actor) = input.actor {
                let link = doll.link(&actor);
                checked(link.validate())?;
                out["link"] = json!(link);
            }
            Ok(out)
        }
        "geometry.mesh" => {
            let recipe: Recipe = decode(item)?;
            mesh_report(&recipe.build(t)?, args)
        }
        _ => bail!("Unknown geometry query {name}"),
    }
}

/// All bulk reads have one stable row per input and a hard response budget.
/// A page token binds the revision, operation, inputs and output selection.
pub fn inspect_at(
    root: &std::path::Path,
    p: &Project,
    revision: &str,
    op: &str,
    a: &Value,
) -> Result<Value> {
    if op == "geometry.layers" {
        return layers::inspect(p, revision, a);
    }
    if op == "geometry.inspect" {
        let name = id(a.text("id")?)?;
        if let Some(rec) = p.scene.recipes.get(&recipes::key(name)) {
            if rec["kind"] == "interior" {
                return interior::inspect(p, revision, name, a);
            }
            if matches!(rec["kind"].as_str(), Some("instances" | "collision" | "pcg")) {
                return instances::inspect(p, revision, name, a);
            }
        }
        return recipes::inspect(p, revision, a);
    }
    let items = a["items"].as_array().context("Expected geometry items")?;
    ensure!((1..=128).contains(&items.len()), "Expected 1–128 requests");
    let bind = world::fingerprint(&(
        revision,
        op,
        items,
        a.flag("buffers"),
        a.get("slice"),
        a.get("level"),
    ));
    let mut start = 0;
    if let Some(cursor) = a.opt("cursor") {
        let (key, offset) = cursor.rsplit_once(':').context("Invalid geometry cursor")?;
        ensure!(
            key == bind,
            "Geometry inputs or revision changed. Restart the query"
        );
        start = offset.parse::<usize>()?;
        ensure!(start < items.len(), "Invalid geometry cursor offset");
    }
    let limit = a.int("limit", 64)?;
    ensure!((1..=128).contains(&limit), "Limit is 1–128 requests");
    let space = if matches!(
        op,
        "geometry.query" | "geometry.sample" | "geometry.scatter"
    ) {
        Some(checked(AuthoredSpace::new(p))?)
    } else {
        None
    };
    let index = space
        .as_ref()
        .filter(|_| op == "geometry.query" && items.len().min(limit as usize) > 4)
        .map(|s| s.physics.query_index());
    let nav = (op == "geometry.sample").then(|| world::Navigation::cook(p));
    let mut rows = vec![];
    let mut bytes = 0;
    for (i, item) in items.iter().enumerate().skip(start).take(limit as usize) {
        let row = (|| -> Result<Value> {
            match (&space, &nav) {
                (Some(space), Some(nav)) => Ok(json!({
                    "samples": checked(space.sample(nav, &decode(item)?))?,
                    "form": p.game.terrain().form,
                    "water": p.game.terrain().water
                })),
                (Some(space), None) if op == "geometry.scatter" => {
                    instances::preview(p, space, item, a)
                }
                (Some(space), None) if matches!(item.opt("type"), Some("nearest" | "region")) => {
                    Ok(json!(checked(space.query(&decode(item)?))?))
                }
                (Some(_), None) if index.is_some() => Ok(json!({
                    "hits": checked(index.as_ref().unwrap().query(p.game.terrain(), &decode(item)?))?
                })),
                (Some(space), None) => Ok(json!({"hits": checked(space.cast(&decode(item)?))?})),
                _ if op == "geometry.collision" => collision::preview(Some(root), p, item, a),
                _ => evaluate(p, op, item, a),
            }
        })()
        .with_context(|| format!("{op} items[{i}]"))?;
        let size = serde_json::to_vec(&row)?.len();
        if bytes + size > 960 * 1024 {
            ensure!(
                !rows.is_empty(),
                "Result for items[{i}] exceeds 960 KiB. Reduce sample count or request a mesh slice"
            );
            break;
        }
        rows.push(row);
        bytes += size;
    }
    let end = start + rows.len();
    Ok(json!({
        "revision": revision,
        "rows": rows,
        "offset": start,
        "total": items.len(),
        "truncated": end < items.len(),
        "cursor": (end < items.len()).then(|| format!("{bind}:{end}"))
    }))
}

#[cfg(test)]
fn inspect(p: &Project, revision: &str, op: &str, a: &Value) -> Result<Value> {
    inspect_at(std::path::Path::new("."), p, revision, op, a)
}

pub fn fit(root: &std::path::Path, p: &mut Project, a: &Value) -> Result<Value> {
    collision::generate(Some(root), p, a)
}

pub fn edit(p: &mut Project, op: &str, a: &Value) -> Result<Value> {
    match op {
        "geometry.layer" => layers::edit(p, a),
        "geometry.generate" => recipes::generate(p, a),
        "geometry.instance" => instances::generate(p, a),
        "geometry.pcg" => pcg::generate(p, a),
        "geometry.interior" => interior::generate(p, a),
        "geometry.remove" => {
            let name = id(a.text("id")?)?;
            match p
                .scene
                .recipes
                .get(&recipes::key(name))
                .and_then(|v| v["kind"].as_str())
            {
                Some("interior") => interior::remove(p, name),
                Some("pcg") => pcg::remove(p, name),
                Some("instances" | "collision") => instances::remove(p, name),
                _ => recipes::remove(p, name),
            }
        }
        _ => bail!("Unknown geometry edit {op}"),
    }
}

#[cfg(test)]
mod tests;

/// Keep asset replacement and public geometry inspection on one source of
/// truth. Callers can compare reports before and after a proposed change.
pub fn stale_fits(p: &Project) -> Value {
    let mut records = vec![];
    for (key, v) in &p.scene.recipes {
        let Some(id) = key.strip_prefix(recipes::PREFIX) else {
            continue;
        };
        if v["kind"] != "collision" {
            continue;
        }
        let issues = collision::stale(p, &v["info"]);
        if issues.as_array().is_some_and(|v| !v.is_empty()) {
            records.push(json!({
                "id": id,
                "issues": issues,
                "shapeCount": v["info"]["shapeCount"],
                "digest": v["info"]["digest"]
            }));
        }
    }
    Value::Array(records)
}

/// Generated collision can reference a model even when no rendered entity
/// uses it. Preserve that attribution through packing and rights checks.
pub fn collision_users(p: &Project, asset: &str) -> Vec<String> {
    p.scene
        .recipes
        .iter()
        .filter_map(|(key, r)| {
            let name = key.strip_prefix(recipes::PREFIX)?;
            if r["kind"] != "collision" {
                return None;
            }
            r["info"]["source"]["assets"]
                .as_array()?
                .iter()
                .any(|v| v["id"] == asset)
                .then(|| format!("collision:{name}"))
        })
        .collect()
}

pub fn check_collision_rights(p: &Project) -> Result<()> {
    for (key, r) in &p.scene.recipes {
        if !key.starts_with(recipes::PREFIX) || r["kind"] != "collision" {
            continue;
        }
        for v in r["info"]["source"]["assets"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let id = v.text("id")?;
            // A grant on a replacement model cannot grant rights to an
            // earlier, private collision source.
            if p.assets.get(id).is_none_or(|a| v["digest"] != a.digest) {
                ensure!(
                    v.flag("distribute"),
                    "Collision {key} uses a previous {id} without permission to distribute"
                );
            }
        }
    }
    Ok(())
}
