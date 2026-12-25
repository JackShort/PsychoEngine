//! Models of the project as sources and obstacles: their triangles in metres,
//! at rest or over a clip, for the simulator.
use crate::{
    doc::{Doc, Shape},
    fault::{Fault, unknown},
    mesh::{self, MOST, Mesh, Solid},
};
use anyhow::Result;
use art::visual::{Imported, Pose, Tress};
use engine::{importers, store::Db};
use glam::{Mat4, Vec3};
use std::{collections::HashMap, fs, path::Path, sync::Arc};
use world::Project;

/// Poses of a clip in a second, if there is room for them.
const RATE: f32 = 30.;
const FORMATS: [&str; 4] = ["glb", "gltf", "model", "prototype"];

/// Find every model that a recipe names, and measure it.
pub fn resolve(db: &Db, p: &Project, doc: &mut Doc) -> Result<()> {
    let cell = doc.cell;
    let mut known: Vec<(crate::doc::Model, crate::doc::Model)> = vec![];
    for (user, m) in doc.models_mut() {
        if let Some((_, done)) = known.iter().find(|(asked, _)| asked == m) {
            *m = done.clone();
            continue;
        }
        let asked = m.clone();
        let Some(asset) = p.assets.get(&m.name).filter(|a| FORMATS.contains(&a.format.as_str())) else {
            let all: Vec<&str> = p.assets.iter().filter(|(_, a)| FORMATS.contains(&a.format.as_str())).map(|(k, _)| k.as_str()).collect();
            if all.is_empty() {
                return Err(super::explain(Fault::new("unknown_model", format!("There is no model `{}`. The project has none yet.", m.name)).fix("Build one or import a GLB first. See guide \"fluid models\"")));
            }
            return Err(super::explain(unknown("model", &m.name, &all)));
        };
        let imported = importers::imported_mesh(&db.root, asset)?;
        let mesh = read(&imported, m).map_err(super::explain)?;
        let all = || mesh.poses.iter().flatten().copied().map(Vec3::from);
        m.low = all().fold(Vec3::MAX, Vec3::min).to_array();
        m.high = all().fold(Vec3::MIN, Vec3::max).to_array();
        m.file = blake3::hash(&mesh.write()).to_hex()[..32].to_owned();
        let size = m.size();
        if size.max_element() < 2. * cell {
            let fits = (size.max_element() / 8. * 1e4).round() / 1e4;
            return Err(super::explain(
                Fault::new("model_too_small", format!("`{user}` is the model `{}`, {} m large, and a cell is {cell} m, so nothing of its shape would be left.", m.name, super::round(size.max_element().into())))
                    .fix(format!("fluid({{ cell: {fits} }}), or scale the model up")),
            ));
        }
        m.solid = Some(Arc::new(Solid::new(mesh, m.hollow)));
        known.push((asked, m.clone()));
    }
    Ok(())
}
/// Put the triangles where the simulator looks for them.
pub fn write(doc: &Doc, run: &Path) -> Result<()> {
    for m in doc.models() {
        let file = run.join(mesh::file(&m.file));
        if let Some(solid) = m.solid.as_ref().filter(|_| !file.is_file()) {
            fs::create_dir_all(run)?;
            engine::project::atomic(&file, &solid.mesh.write())?;
        }
    }
    Ok(())
}
/// What somebody has to know about how the models came out.
pub fn notices(doc: &Doc) -> Vec<String> {
    let mut out = vec![];
    let colliders = doc.colliders.iter().filter_map(|c| if let Shape::Model(m) = &c.body.shape { Some((&c.name, m)) } else { None });
    for (user, m) in colliders {
        let Some(solid) = &m.solid else { continue };
        let open = solid.closed.iter().filter(|c| !**c).count();
        if open > 0 && !m.hollow {
            out.push(format!(
                "{} the surface of `{user}` has holes or lies open, so gas goes around it as around a skin one cell thick, and what is behind it counts as air. Close the model if it is meant to be solid, or say hollow: true.",
                if open == solid.closed.len() { "All of".into() } else { format!("{:.0} % of", 100. * open as f32 / solid.closed.len() as f32) }
            ));
        }
        let thick = m.thick();
        if thick > 0. && thick < doc.cell {
            out.push(format!(
                "Walls of `{user}` are only {} m thick and a cell is {} m, so they count as one cell thick, and an opening may lose as much of its width. Nothing gets through them either way. Only cells of {} m would keep their shape.",
                super::round(thick.into()),
                doc.cell,
                super::round((thick * 0.5).into())
            ));
        }
    }
    out
}

fn read(data: &Imported, m: &crate::doc::Model) -> crate::fault::Result<Mesh> {
    let (model, rig) = (&data.model, &data.model.rig);
    let clip = match &m.clip {
        None => None,
        Some(name) => {
            let names: Vec<&str> = rig.clips.iter().map(|c| c.name.as_str()).collect();
            if names.is_empty() {
                return Err(Fault::new("no_clip", format!("The model `{}` has no clips.", m.name)).fix("Leave out clip, or move the model with .path([[0, [0, 0, 0]], …])"));
            }
            Some(names.iter().position(|n| n == name).ok_or_else(|| unknown("clip", name, &names))?)
        }
    };
    let stream = if model.detail.is_some() { &data.detail } else { &data.stream };
    let named = |i: usize| {
        let p = &model.pieces[i];
        [p.material_name.as_deref(), p.node.and_then(|n| rig.nodes.get(n)).map(|n| n.name.as_str())]
    };
    let whole: Vec<usize> = (0..model.pieces.len()).filter(|i| model.pieces[*i].tress != Some(Tress::Strands)).collect();
    let mut names: Vec<&str> = whole.iter().flat_map(|i| named(*i)).flatten().filter(|n| !n.is_empty()).collect();
    names.sort_unstable();
    names.dedup();
    if let Some(part) = m.parts.iter().find(|p| !names.contains(&p.as_str())) {
        return Err(unknown("part", part, &names));
    }
    // Every corner once, so that the surface holds together where materials or
    // texture seams meet. Corners that move in different ways stay apart.
    type Corner = ([u32; 3], Option<usize>, Option<usize>, [u16; 4], [u8; 4]);
    let mut known: HashMap<Corner, u32> = HashMap::new();
    let mut corners: Vec<(u32, usize)> = vec![];
    let mut triangles = vec![];
    for i in whole.into_iter().filter(|i| m.parts.is_empty() || named(*i).iter().flatten().any(|n| m.parts.iter().any(|p| p == n))) {
        let piece = &model.pieces[i];
        let [first, count] = if model.detail.is_some() { model.range(0, i) } else { [piece.first, piece.count] };
        for t in stream.indices[first as usize..][..count as usize].as_chunks::<3>().0 {
            let t = t.map(|v| {
                let c = &stream.vertices[v as usize];
                // Zero has two signs.
                let place = c.pos.map(|x| (x + 0.).to_bits());
                let (joints, weights) = if piece.skin.is_some() { (c.joints, c.weights) } else { Default::default() };
                *known.entry((place, piece.node, piece.skin, joints, weights)).or_insert_with(|| {
                    corners.push((v, i));
                    corners.len() as u32 - 1
                })
            });
            if t[0] != t[1] && t[1] != t[2] && t[2] != t[0] {
                triangles.push(t);
            }
        }
    }
    if triangles.is_empty() {
        return Err(Fault::new("empty_model", format!("The model `{}` has no surface.", m.name)));
    }
    if triangles.len() > MOST || corners.len() > MOST {
        return Err(Fault::new("model_too_large", format!("The model `{}` has {} triangles. It may have {MOST}.", m.name, triangles.len())).fix("Name only the parts that matter, parts: [\"…\"]"));
    }
    let seconds = clip.map_or(0., |c| rig.clips[c].length);
    let count = if seconds > 0. { ((seconds * RATE).ceil() as usize).clamp(2, 2 + MOST / corners.len()) } else { 1 };
    let correction = model.correction.as_ref().map_or(Mat4::IDENTITY, Mat4::from_cols_array);
    let mut pose = Pose::default();
    let poses = (0..count)
        .map(|k| {
            let time = seconds * k as f32 / (count - usize::from(m.once && count > 1)) as f32;
            rig.sample(&data.stream.keys, clip, time, !m.once, &mut pose);
            corners
                .iter()
                .map(|(v, i)| {
                    let (c, piece) = (&stream.vertices[*v as usize], &model.pieces[*i]);
                    let p = Vec3::from(c.pos);
                    let at = match piece.skin {
                        Some(s) => c.joints.iter().zip(&c.weights).filter(|(_, w)| **w > 0).map(|(j, w)| pose.joints[pose.starts[s] + *j as usize].transform_point3(p) * (f32::from(*w) / 255.)).sum(),
                        None => piece.node.map_or(p, |n| pose.world[n].transform_point3(p)),
                    };
                    correction.transform_point3(at).to_array()
                })
                .collect()
        })
        .collect();
    Ok(Mesh { triangles, poses, seconds, once: m.once })
}
