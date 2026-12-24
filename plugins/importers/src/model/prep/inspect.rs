use super::*;

/// Limit work and allocation to the requested page for per-vertex queries.
pub(super) fn indexed(
    total: usize,
    bind: &str,
    a: &Value,
    row: impl Fn(usize) -> Value,
) -> Result<Value> {
    let start = if let Some(cursor) = a.opt("cursor") {
        let Some((owner, i)) = cursor.rsplit_once(':') else {
            bail!("invalid cursor")
        };
        if owner != bind {
            return fault(
                "cursor_expired",
                "Model revision or sample changed",
                json!({"current":bind}),
            );
        }
        i.parse::<usize>()?
    } else {
        0
    };
    ensure!(start <= total, "invalid model cursor");
    let mut rows = vec![];
    let mut bytes = 0;
    for i in (start..total).take(a.int("limit", 25)?.clamp(1, 250) as usize) {
        let item = row(i);
        let len = serde_json::to_vec(&item)?.len();
        if !rows.is_empty() && bytes + len > 65536 {
            break;
        }
        bytes += len;
        rows.push(item);
    }
    let end = start + rows.len();
    Ok(
        json!({"rows":rows,"total":total,"source":bind,"truncated":end<total,"cursor":(end<total).then(||format!("{bind}:{end}"))}),
    )
}

/// Use one clip, gait and constraint sampler for character sockets and
/// the existing skinned vertex inspection tables.
pub(super) struct Sample {
    pub pose: Pose,
    pub status: PoseStats,
    pub control: world::Presentation,
    pub seconds: f32,
    pub clip: Option<usize>,
}
pub(super) fn sample(data: &Imported, asset: &Asset, a: &Value) -> Result<Sample> {
    let model=&data.model;
    let rig=&model.rig;
    let mut seconds = a["seconds"].as_f64().unwrap_or(0.) as f32;
    ensure!(seconds.abs() <= 1e6, "invalid pose time");
    let mut clip = a
        .opt("clip")
        .map(|name| {
            rig.clip_index(name)
                .with_context(|| format!("unknown clip {name}"))
        })
        .transpose()?;
    let looping = a["looping"].as_bool().unwrap_or(false);
    let mut control = world::Presentation::default();
    if let Some(v) = a.get("animation") {
        control
            .animate(None, None, Some(serde_json::from_value(v.clone())?))
            .map_err(anyhow::Error::msg)?;
    }
    let xf = correction(model);
    if control
        .animation
        .as_ref()
        .is_some_and(|a| a.locomotion.is_some())
    {
        let db =
            world::visual::MotionIndex::new(&search::tracks(asset)?).map_err(anyhow::Error::msg)?;
        control.clip = a.opt("clip").map(String::from);
        control.seconds = seconds;
        db.preview(
            &mut control,
            Mat4::IDENTITY,
            1.,
            a["floor"].as_f64().unwrap_or(0.) as f32,
        )
        .map_err(anyhow::Error::msg)?;
        clip = control.clip.as_deref().and_then(|s| rig.clip_index(s));
        ensure!(clip.is_some(), "motion index does not match the model");
        seconds = control.seconds;
    }
    let mut pose = Pose::default();
    let status = rig.controlled(
        &data.stream.keys,
        Playback {
            clip,
            seconds,
            speed: 1.,
            looping,
            model: xf,
            animation: control.animation.as_ref(),
        },
        &mut pose,
    );
    Ok(Sample {pose, status, control, seconds, clip})
}

pub fn inspect(root: &DiskPath, p: &Project, revision: &str, op: &str, a: &Value) -> Result<Value> {
    let name = id(a.text("id")?)?;
    let asset = p.assets.get(name).context("unknown model asset")?;
    if op == "models.match" {
        return search::search(asset, revision, a);
    }
    let package = load(root, asset)?;
    let data = &package.imported;
    let model = &data.model;
    let rig = &model.rig;
    let table = a.opt("table").unwrap_or(if op == "models.pose" {
        "nodes"
    } else {
        "pieces"
    });
    let fine = match a.opt("lod").unwrap_or("fine") {
        "fine" => true,
        "coarse" => false,
        _ => bail!("lod must be coarse or fine"),
    };
    let part = a.int("piece", 0)? as usize;
    let Sample {pose,status,control,seconds,clip:_} = sample(data,asset,a)?;
    let xf=correction(model);
    let query = engine::error::page_query(a, &["limit", "session", "revision"]);
    let bind = world::fingerprint(&(revision, op, &asset.digest, &query));
    let mut result = match table {
        "motion" => search::page(asset, a, &bind)?,
        "nodes" => indexed(rig.nodes.len(), &bind, a, |i| {
            let n = &rig.nodes[i];
            let world = xf * pose.world[i];
            json!({"index":i,"name":n.name,"key":format!("#{i}"),"parent":n.parent,"rest":n.rest,
                "matrix":world.to_cols_array(),"position":world.w_axis.truncate().to_array(),"matrixOnly":n.matrix.is_some()})
        })?,
        "morphs" => {
            let lookup = rig
                .morphs
                .iter()
                .flat_map(|(&node, targets)| (0..targets.len()).map(move |i| (node, i)))
                .collect::<Vec<_>>();
            indexed(lookup.len(), &bind, a, |i| {
                let (node, t) = lookup[i];
                let target = &rig.morphs[&node][t];
                json!({"node":node,"name":rig.nodes[node].name,"index":t,"target":target.name,
                       "rest":target.weight,"weight":pose.morphs[&node][t],"key":format!("#{t}")})
            })?
        }
        "bones" => {
            let mut rows = vec![];
            let mut counts = rig
                .skins
                .iter()
                .map(|s| vec![(0usize, 0f32); s.joints.len()])
                .collect::<Vec<_>>();
            for (i, piece) in model.pieces.iter().enumerate() {
                let Some(skin) = piece.skin else { continue };
                let (g, indices) = geometry(data, fine, i);
                for index in unique(indices) {
                    let v = &g.vertices[index as usize];
                    for (j, w) in v.joints.into_iter().zip(v.weights) {
                        if w == 0 {
                            continue;
                        }
                        let (vertices, sum) = &mut counts[skin][j as usize];
                        *vertices += 1;
                        *sum += w as f32 / 255.;
                    }
                }
            }
            for (skin, s) in rig.skins.iter().enumerate() {
                for (joint, &node) in s.joints.iter().enumerate() {
                    let matrix = xf * pose.world[node];
                    let (vertices, sum) = counts[skin][joint];
                    rows.push(json!({"skin":skin,"joint":joint,"node":node,"name":rig.nodes[node].name,"parent":rig.nodes[node].parent,
                        "position":matrix.w_axis.truncate().to_array(),"matrix":matrix.to_cols_array(),"inverseBind":s.inverse[joint],
                        "influencedVertices":vertices,"weightSum":sum}));
                }
            }
            page(rows, &bind, a)?
        }
        "clips" => indexed(rig.clips.len(), &bind, a, |i| {
            let c = &rig.clips[i];
            let timing = &asset.settings["motion"][&c.name];
            json!({"index":i,"name":c.name,"seconds":c.length,"channels":c.channels.len(),
                "markers":timing["markers"],"rootSamples":timing["root"].as_array().map_or(0,Vec::len)})
        })?,
        "pieces" => indexed(model.pieces.len(), &bind, a, |i| {
            let p = &model.pieces[i];
            let (_, high) = geometry(data, true, i);
            json!({"index":i,"node":p.node,"skin":p.skin,"min":p.min,"max":p.max,
                "coarseTriangles":p.count/3,"triangles":high.len()/3,"material":p.material})
        })?,
        "triangles" => {
            let piece = model.pieces.get(part).context("piece out of range")?;
            let (g, indices) = geometry(data, fine, part);
            indexed(indices.len() / 3, &bind, a, |i| {
                let ids = [indices[i * 3], indices[i * 3 + 1], indices[i * 3 + 2]];
                let vertices = ids.map(|index| &g.vertices[index as usize]);
                let [p, q, r] = ids.map(|j| {
                    model_point(
                        xf,
                        piece,
                        &pose,
                        &g.vertices[j as usize],
                        piece.deformed(g, fine, j, &pose).0,
                    )
                });
                let normal = (q - p).cross(r - p);
                json!({"index":i,"piece":part,"vertices":ids,"uv":vertices.map(|v|v.uv),
                    "positions":[p.to_array(),q.to_array(),r.to_array()],
                    "area":normal.length()*0.5,"normal":normal.normalize_or_zero().to_array()})
            })?
        }
        "weights" | "vertices" => {
            let piece = model.pieces.get(part).context("piece out of range")?;
            let (g, indices) = geometry(data, fine, part);
            let ids = unique(indices);
            indexed(ids.len(), &bind, a, |i| {
                let v = &g.vertices[ids[i] as usize];
                let weights = if let Some(skin) = piece.skin {
                    v.joints.iter().zip(v.weights).filter(|(_,w)|*w!=0).map(|(&j,w)|{
                    let k=rig.skins[skin].joints[j as usize];
                    json!({"joint":j,"node":k,"name":rig.nodes[k].name,"weight":w as f32/255.})
                }).collect::<Vec<_>>()
                } else {
                    vec![]
                };
                let (point, normal) = piece.deformed(g, fine, ids[i], &pose);
                json!({"index":ids[i],"piece":part,"uv":v.uv,"bind":v.pos,"localNormal":normal.to_array(),
                    "position":model_point(xf,piece,&pose,v,point).to_array(),"influences":weights})
            })?
        }
        "materials" => indexed(package.maps.len(), &bind, a, |i| {
            let raw = &package.maps[i];
            let variants = material::parse(raw)
                .unwrap_or_default()
                .iter()
                .map(|v| json!({"edge":v.edge,"bytes":v.bytes.len(),"flags":v.flags}))
                .collect::<Vec<_>>();
            json!({"index":i,"digest":world::digest(raw),"variants":variants})
        })?,
        "uv" | "charts" | "seams" | "overlaps" => {
            uvinfo::Analysis::read(data, fine)?.page(table, &bind, a)?
        }
        _ => bail!(
            "choose pieces, nodes, bones, clips, motion, triangles, vertices, weights, morphs, materials, uv, charts, seams or overlaps"
        ),
    };
    let (lo, hi) = bounds(data, &pose, fine);
    result["asset"] = json!(name);
    result["revision"] = json!(revision);
    result["digest"] = json!(asset.digest);
    result["table"] = json!(table);
    result["lod"] = json!(if fine { "fine" } else { "coarse" });
    result["summary"] = json!({"pieces":model.pieces.len(),"clips":rig.clips.len(),"nodes":rig.nodes.len(),"skins":rig.skins.len(),
        "joints":rig.joint_count(),"maps":package.maps.len(),"triangles":(data.stream.indices.len()/3).max(model.fine_triangles()),
        "coarseTriangles":data.stream.indices.len()/3,"min":lo.to_array(),"max":hi.to_array(),"size":(hi-lo).to_array(),"metres":true,
        "clip":a["clip"],"seconds":seconds,"layers":status.layers,"look":status.look,"ik":status.ik,
        "morphTargets":rig.morph_count(),"morphControls":status.morphs,
        "missingClips":status.missing_clips,"unresolvedTargets":status.unresolved});
    if !model.steps.is_empty() {
        result["summary"]["levels"] = model.steps.iter().map(|s| json!({"below":s.below,"triangles":s.ranges.iter().map(|r| r[1] / 3).sum::<u32>()})).collect();
    }
    if let Some(details) = package.report.get("preparation") {
        result["preparation"] = details.clone();
    }
    if let Some(colors) = package.report.get("vertexColors") {
        result["summary"]["vertexColors"] = colors.clone();
    }
    if let Some(gait) = control
        .animation
        .as_ref()
        .and_then(|a| a.locomotion.as_ref())
    {
        result["summary"]["clip"] = json!(control.clip);
        let surfaces=pose.footprints.iter().filter_map(|row|{
            let probe=art::visual::SoleProbe::new(model,&data.stream,fine.then_some(&data.detail),&row.node)?;
            probe.measure(xf,&pose)
        }).collect::<Vec<_>>();
        result["summary"]["locomotion"] = json!({"decision":gait.decision,"pelvisDrop":status.pelvis_drop,"plants":status.plants,"contacts":pose.footprints,"surfaces":surfaces});
    }
    Ok(result)
}
fn unique(indices: &[u32]) -> Vec<u32> {
    let mut ids = indices.to_vec();
    ids.sort_unstable();
    ids.dedup();
    ids
}
