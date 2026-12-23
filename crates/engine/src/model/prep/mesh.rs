//! Immutable, object-local binding data. Only verified project assets can be
//! read here. Geometry is always sampled at rest, independent of play state.
use super::*;
pub mod schema;
#[cfg(test)]
mod tests;

/// Load the same pre-catalog geometry for simulation binding and the cooker.
/// Key/channel offsets and indices here are local to exactly one asset.
pub fn imported(root: &DiskPath, asset: &Asset) -> Result<Imported> {
    Ok(load(root, asset)?.imported)
}

/// The same geometry from bytes that are not in the blob store yet.
pub fn decode(asset: &Asset, bytes: &[u8]) -> Result<Imported> {
    Ok(super::decode(asset, bytes)?.imported)
}

const VERSION: u32 = 1;
const ROW_LIMIT: u32 = 4096;
const PAGE_BYTES: usize = 512 * 1024;
const TABLES: [&str; 7] = [
    "pieces",
    "nodes",
    "joints",
    "vertices",
    "triangles",
    "targets",
    "morphs",
];

/// The first vertex referenced in this piece is 0. Keep seam duplicates and
/// indices shared between pieces. Coarse and detail have unrelated numbering.
struct Addresses {
    by_piece: Vec<u32>,
    by_stream: Vec<u32>,
}
impl Addresses {
    fn new(g: &Stream, indices: &[u32]) -> Self {
        let mut by_piece = Vec::new();
        let mut by_stream = vec![u32::MAX; g.vertices.len()];
        for &vertex in indices {
            let id = &mut by_stream[vertex as usize];
            if *id == u32::MAX {
                *id = by_piece.len() as u32;
                by_piece.push(vertex);
            }
        }
        Self {
            by_piece,
            by_stream,
        }
    }
}

struct Page {
    source: String,
    start: usize,
    limit: usize,
}
impl Page {
    fn new(source: String, a: &Value) -> Result<Self> {
        let start = if let Some(cursor) = a.opt("cursor") {
            let (binding, offset) = cursor.rsplit_once(':').context("invalid mesh cursor")?;
            if binding != source {
                return fault(
                    "cursor_expired",
                    "The revision, mesh or requested table changed",
                    json!({"current":source}),
                );
            }
            offset.parse::<usize>()?
        } else {
            0
        };
        let limit = a.int("limit", 128)?;
        ensure!(
            (1..=ROW_LIMIT).contains(&limit),
            "mesh limit must be 1..{ROW_LIMIT}"
        );
        Ok(Self {
            source,
            start,
            limit: limit as usize,
        })
    }
    fn rows(&self, total: usize, mut row: impl FnMut(usize) -> Result<Value>) -> Result<Value> {
        ensure!(self.start <= total, "mesh cursor out of range");
        let mut bytes = 2;
        let mut rows = Vec::new();
        for i in (self.start..total).take(self.limit) {
            let item = row(i)?;
            bytes += serde_json::to_vec(&item)?.len() + 1;
            if bytes > PAGE_BYTES {
                ensure!(
                    !rows.is_empty(),
                    "a single mesh row exceeds the page budget"
                );
                break;
            }
            rows.push(item)
        }
        let end = self.start + rows.len();
        let cursor = (end < total).then(|| format!("{}:{end}", self.source));
        Ok(
            json!({"start":self.start,"rows":rows,"total":total,"truncated":cursor.is_some(),"cursor":cursor}),
        )
    }
}

pub fn read(root: &DiskPath, project: &Project, revision: &str, a: &Value) -> Result<Value> {
    let name = id(a.text("id")?)?;
    let asset = project.assets.get(name).context("unknown model asset")?;
    let data = imported(root, asset)?;
    read_asset(name, asset, &data, revision, a)
}

fn read_asset(
    name: &str,
    asset: &Asset,
    data: &Imported,
    revision: &str,
    a: &Value,
) -> Result<Value> {
    let table = a.opt("table").unwrap_or("pieces");
    ensure!(TABLES.contains(&table), "unknown mesh table");
    let lod = a.opt("lod").unwrap_or("fine");
    ensure!(
        matches!(lod, "coarse" | "fine"),
        "mesh LOD must be coarse or fine"
    );
    let model = &data.model;
    let rig = &model.rig;
    let detail = lod == "fine" && model.detail.is_some();
    let stream = if detail { &data.detail } else { &data.stream };
    let piece = a.int("piece", 0)? as usize;
    let part = model.pieces.get(piece).context("piece out of range")?;
    let (mesh_id, rig_id) = data.mesh_ids();
    // Material-only replacement preserves the GPU address space, but the
    // immutable cooker must also reject mixing rows across those revisions.
    let pin = world::fingerprint(&(
        "models.mesh",
        VERSION,
        name,
        &asset.digest,
        &asset.settings,
        &mesh_id,
    ));
    if a.opt("pin").is_some_and(|p| p != pin) {
        return fault(
            "mesh_changed",
            "Rediscover the model and restart the cook",
            json!({"asset":name,"pin":pin,"meshId":mesh_id}),
        );
    }
    let owner = world::fingerprint(&(revision, &pin, lod, table, piece));
    let page = Page::new(owner, a)?;
    let xf = correction(model);
    let mut pose = Pose::default();
    rig.sample(&data.stream.keys, None, 0., false, &mut pose);
    ensure!(
        pose.world
            .iter()
            .chain(&pose.joints)
            .all(|m| (xf * (*m)).is_finite()),
        "non-finite bind pose"
    );
    let first = |i: usize| {
        if detail {
            model.detail.as_ref().unwrap().ranges[i][0]
        } else {
            model.pieces[i].first
        }
    };
    let mut result = match table {
        "pieces" => {
            let mut seen = vec![usize::MAX; stream.vertices.len()];
            page.rows(model.pieces.len(), |i| {
                let p = &model.pieces[i];
                let (_, indices) = geometry(data, detail, i);
                let mut vertices = 0;
                for &id in indices {
                    let last = &mut seen[id as usize];
                    if *last != i {
                        vertices += 1;
                        *last = i
                    }
                }
                Ok(json!({"index":i,"node":p.node,"skin":p.skin,"materialIndex":p.material.texture,
                    "material":p.material,"streamFirst":first(i),"vertices":vertices,
                    "triangles":indices.len()/3,"targets":p.targets(detail).map_or(0,|s|s.scales.len())}))
            })?
        }
        "nodes" => page.rows(rig.nodes.len(), |i| {
            let node = &rig.nodes[i];
            let local = node.matrix.unwrap_or_else(|| node.rest.matrix().to_cols_array());
            Ok(json!({"index":i,"poseKey":i,"key":format!("#{i}"),"name":node.name,"parent":node.parent,
                "local":local,"matrix":(xf*pose.world[i]).to_cols_array()}))
        })?,
        "joints" => page.rows(rig.joint_count(), |i| {
            let skin = pose.starts.partition_point(|&s| s <= i) - 1;
            let joint = i - pose.starts[skin];
            let s = &rig.skins[skin];
            let node = s.joints[joint];
            Ok(json!({"index":i,"skin":skin,"joint":joint,"node":node,"poseKey":node,
                "inverseBind":s.inverse[joint],"palette":(xf*pose.joints[i]).to_cols_array()}))
        })?,
        "targets" => {
            let targets = part.node.and_then(|n| rig.morphs.get(&n));
            page.rows(targets.map_or(0, Vec::len), |t| {
                let target = &targets.unwrap()[t];
                Ok(json!({"index":t,"node":part.node,"name":target.name,"weight":target.weight,
                    "scale":part.targets(detail).context("missing morph span")?.scales[t]}))
            })?
        }

        _ => {
            let (g, ids) = geometry(data, detail, piece);
            let map = Addresses::new(g, ids);
            let vertices = map.by_piece.len();
            match table {
                "triangles" => page.rows(ids.len() / 3, |i| {
                    let stream_indices = [ids[i * 3], ids[i * 3 + 1], ids[i * 3 + 2]];
                    let indices = stream_indices.map(|v| map.by_stream[v as usize]);
                    Ok(json!({"index":i,"indices":indices,"streamIndices":stream_indices}))
                })?,
                "vertices" => page.rows(vertices, |i| {
                    let index = map.by_piece[i];
                    let v = g.vertices[index as usize];
                    let (local, normal) = part.deformed(g, detail, index, &pose);
                    let model_position = model_point(xf, part, &pose, &v, local);
                    ensure!(local.is_finite() && model_position.is_finite(), "non-finite rest position");
                    let nodes = part.skin.map(|s| v.joints.map(|j| rig.skins[s].joints[j as usize]));
                    let raw = Vec3::from_array([v.normal[0], v.normal[1], v.normal[2]].map(|c| c as f32 / 127.));
                    Ok(json!({"index":i,"streamIndex":index,"position":v.pos,"normal":raw.normalize_or(Vec3::Y).to_array(),
                        "normalBytes":v.normal,"uv":v.uv,"color":v.color,"weights":v.weights,
                        "joints":v.joints,"nodes":nodes,"restPosition":model_position.to_array(),
                        "morphedPosition":local.to_array(),"morphedNormal":normal.to_array()}))
                })?,
                "morphs" => {
                    let span = part.targets(detail);
                    page.rows(vertices * span.map_or(0, |s| s.scales.len()), |i| {
                        let s = span.context("missing morph span")?;
                        let target = i / vertices;
                        let vertex = i % vertices;
                        let index = map.by_piece[vertex];
                        let delta = s.delta(g, target, index);
                        let displacement = delta.displacement(s.scales[target]);
                        ensure!(displacement.is_finite(), "non-finite morph displacement");
                        Ok(json!({"index":i,"target":target,"vertex":vertex,"streamIndex":index,
                            "position":displacement.to_array(),"normal":delta.direction().to_array()}))
                    })?
                }
                _ => bail!("unknown mesh table"),
            }
        }
    };
    let info = json!({
        "version":VERSION,"revision":revision,"asset":name,"assetKey":world::plugin::entity_key(name),
        "digest":asset.digest,"meshId":mesh_id,"rigId":rig_id,"pin":pin,"table":table,
        "lod":lod,"stream":if detail {"fine"}else{"coarse"},"piece":piece,
        "summary":{
            "pieces":model.pieces.len(),"nodes":rig.nodes.len(),"skins":rig.skins.len(),
            "joints":rig.joint_count(),"hasDetail":model.detail.is_some(),"correction":xf.to_cols_array(),
            "streamVertices":stream.vertices.len(),"streamIndices":stream.indices.len(),
            "selected":{"node":part.node,"skin":part.skin,"materialIndex":part.material.texture,
                "streamFirst":first(piece)}
        }
    });
    result
        .as_object_mut()
        .unwrap()
        .extend(info.as_object().unwrap().clone());
    Ok(result)
}
