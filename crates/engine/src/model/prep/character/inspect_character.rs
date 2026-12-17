use super::*;

fn matched(c: &Character, data: &Imported) -> Result<()> {
    let rig = &data.model.rig;
    let parts = data.model.pieces.len();
    let k = &c.skeleton;
    c.profile.validate(c.body_pieces.len())?;
    let first_face = k
        .nodes
        .checked_add(k.sockets.len())
        .context("character node count overflow")?;
    ensure!(
        first_face <= rig.nodes.len()
            && k.roles.values().all(|&j| j < k.nodes)
            && (first_face..rig.nodes.len()).all(|i| rig.morphs.contains_key(&i)
                && rig.nodes[i]
                    .parent
                    .is_some_and(|j| (k.nodes..first_face).contains(&j))),
        "character skeleton metadata no longer matches the model"
    );
    for (name, v) in &k.sockets {
        let node = rig.nodes.get(v.node).context("missing socket node")?;
        ensure!(
            node.parent == Some(v.parent)
                && v.parent < k.nodes
                && node.name == format!("socket.{name}"),
            "invalid socket binding {name}"
        );
    }
    for clip in k.expressions.values().chain(k.actions.values()) {
        ensure!(
            rig.clip_index(clip).is_some(),
            "missing character clip {clip}"
        );
    }
    let ids = c
        .body_pieces
        .iter()
        .flatten()
        .chain(c.parts.values().flat_map(|s| &s.pieces));
    ensure!(
        ids.copied().eq(0..parts),
        "character material sections no longer match the model"
    );
    Ok(())
}
fn quality(data: &Imported) -> Value {
    let model = &data.model;
    let rig = &model.rig;
    let item = |g: &Stream| {
        json!({"triangles":g.indices.len()/3,"vertices":g.vertices.len(),"bytes":g.byte_len(),
        "nodes":rig.nodes.len(),"joints":rig.joint_count(),"morphTargets":rig.morph_count(),"clips":rig.clips.len()})
    };
    json!({"coarse":item(&data.stream),"fine":item(if model.detail.is_some(){&data.detail}else{&data.stream}),
        "threshold":model.detail.as_ref().map(|d|d.threshold),"sharedRig":true})
}
fn regions(c: &Character, model: &Model) -> Vec<Value> {
    let mut rows = vec![];
    for (i, piece) in model.pieces.iter().enumerate() {
        let body = c.body_pieces.iter().position(|&v| v == Some(i));
        let names = c
            .profile
            .regions
            .iter()
            .filter_map(|(name, list)| body.filter(|k| list.contains(k)).map(|_| name))
            .collect::<Vec<_>>();
        let part = c.parts.iter().find(|(_, p)| p.pieces.contains(&i));
        rows.push(json!({"piece":i,"bodyPiece":body,"regions":names,"slot":part.map(|v|v.0),
            "node":piece.node,"skin":piece.skin,"material":piece.material,"coarseTriangles":piece.count/3,
            "fineTriangles":model.detail.as_ref().map_or(piece.count,|level|level.ranges[i][1])/3}));
    }
    rows
}
fn nodes(
    c: &Character,
    rig: &Rig,
    xf: Mat4,
    pose: &Pose,
    bind: &Pose,
    sockets: bool,
) -> Vec<Value> {
    let k = &c.skeleton;
    let row = |id: &str, index: usize, accepts: &[String]| {
        let m = xf * pose.world[index];
        let original = xf * bind.world[index];
        let n = &rig.nodes[index];
        json!({"id":id,"node":index,"key":format!("#{index}"),"name":n.name,"parent":n.parent,
            "position":m.w_axis.truncate().to_array(),"matrix":m.to_cols_array(),
            "bindPosition":original.w_axis.truncate().to_array(),"bind":original.to_cols_array(),"accepts":accepts})
    };
    if sockets {
        k.sockets
            .iter()
            .map(|(name, s)| row(name, s.node, &s.accepts))
            .collect()
    } else {
        k.roles.iter().map(|(name, &i)| row(name, i, &[])).collect()
    }
}
fn controls(c: &Character, rig: &Rig, pose: &Pose, g: &Stream) -> Vec<Value> {
    let mut rows = vec![];
    for (name, clip) in &c.skeleton.expressions {
        let label = &rig.clips[rig.clip_index(clip).expect("verified expression")];
        for ch in &label.channels {
            let Path::Weights(first) = ch.path else {
                continue;
            };
            let first = first as usize;
            let values = g.keys[ch.first as usize].value;
            for (i, (target, value)) in rig.morphs[&ch.node][first..].iter().zip(values).enumerate()
            {
                if (value - target.weight).abs() < 1e-7 {
                    continue;
                }
                rows.push(json!({"expression":name,"clip":clip,"node":ch.node,"name":rig.nodes[ch.node].name,
                  "index":first+i,"target":target.name,"rest":target.weight,"full":value,"sample":pose.morphs[&ch.node][first+i]}));
            }
        }
    }
    rows
}

pub fn character(root: &DiskPath, p: &Project, revision: &str, a: &Value) -> Result<Value> {
    let name = id(a.text("id")?)?;
    let asset = p.assets.get(name).context("unknown character")?;
    let existing = record(asset)?;
    let preview = existing.is_none() || a.get("profile").is_some() || a.get("parts").is_some();
    let plan = if preview {
        assemble::build(root, p, name, a)?
    } else {
        Plan {
            package: load(root, asset)?,
            character: existing.context("no character record")?,
            metadata: Value::Null,
            inputs: Inputs::default(),
            issues: vec![],
            attempts: vec![],
        }
    };
    let c = &plan.character;
    let data = &plan.package.imported;
    matched(c, data)?;
    let rig = &data.model.rig;
    let args = controls::preview(a, &c.skeleton)?;
    let inspect::Sample {
        pose,
        status,
        seconds,
        clip,
        ..
    } = inspect::sample(data, asset, &args)?;
    let mut bind = Pose::default();
    rig.sample(&data.stream.keys, None, 0., false, &mut bind);
    let xf = correction(&data.model);
    let fine = match a.opt("lod").unwrap_or("fine") {
        "fine" => true,
        "coarse" => false,
        _ => bail!("choose fine or coarse"),
    };
    let table = a.opt("table").unwrap_or("sockets");
    let rows = match table {
        "sockets" | "roles" => nodes(c, rig, xf, &pose, &bind, table == "sockets"),
        "controls" => controls(c, rig, &pose, &data.stream),
        "regions" => regions(c, &data.model),
        "parts" => c
            .parts
            .iter()
            .map(|(name, s)| json!({"slot":name,"part":s}))
            .collect(),
        "fit" => fitting::check(data, c, &pose, fine)?,
        "actions" => c
            .skeleton
            .actions
            .iter()
            .map(|(name, clip)| {
                let c = &rig.clips[rig.clip_index(clip).expect("verified action")];
                json!({"id":name,"clip":clip,"seconds":c.length,"channels":c.channels.len()})
            })
            .collect(),
        _ => bail!("choose sockets, roles, controls, regions, parts, actions or fit"),
    };
    let mut query = a.clone();
    for key in ["limit", "cursor", "session", "revision"] {
        query.as_object_mut().unwrap().remove(key);
    }
    let mut result = page(
        rows,
        &world::fingerprint(&("models.character", revision, &c.digest, query)),
        a,
    )?;
    let (min, max) = bounds(data, &pose, fine);
    let draft = plan.details();
    result["revision"] = json!(revision);
    result["asset"] = json!(name);
    result["digest"] = json!(asset.digest);
    result["table"] = json!(table);
    result["preview"] = json!(preview);
    result["compatible"] = draft["compatible"].clone();
    result["issues"] = draft["issues"].clone();
    result["summary"] = draft;
    result["summary"]["quality"] = quality(data);
    result["summary"]["hiddenBodyPieces"] = json!(
        c.body_pieces
            .iter()
            .enumerate()
            .filter_map(|(i, item)| item.is_none().then_some(i))
            .collect::<Vec<_>>()
    );
    result["pose"] = json!({"clip":clip.map(|i|&rig.clips[i].name),"seconds":seconds,
        "animation":args.get("animation").cloned().unwrap_or_else(||json!({})),
        "min":min.to_array(),"max":max.to_array(),"lod":if fine{"fine"}else{"coarse"},
        "layers":status.layers,"look":status.look,"ik":status.ik,"morphs":status.morphs,
        "missingClips":status.missing_clips,"unresolvedTargets":status.unresolved});
    Ok(result)
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Requires {
    roles: Vec<String>,
    sockets: Vec<String>,
    expressions: Vec<String>,
    actions: Vec<String>,
    accepts: Vec<String>,
    parts: Vec<String>,
    fit: BTreeMap<String, [f32; 2]>,
    distribute: Option<bool>,
}

pub fn cast(p: &Project, revision: &str, a: &Value) -> Result<Value> {
    let required: Requires =
        serde_json::from_value(a.get("requires").cloned().unwrap_or_else(|| json!({})))?;
    ensure!(
        required.roles.len()
            + required.sockets.len()
            + required.expressions.len()
            + required.actions.len()
            + required.accepts.len()
            + required.parts.len()
            + required.fit.len()
            <= 128,
        "use at most 128 character requirements"
    );
    ensure!(
        required
            .fit
            .values()
            .all(|v| v[0].is_finite() && v[1].is_finite() && v[0] <= v[1]),
        "invalid measurement interval"
    );
    let mut rows = vec![];
    let mut registered = 0;
    let mut available = 0;
    for (id, asset) in &p.assets {
        let Some(c) = record(asset)? else { continue };
        registered += 1;
        let k = &c.skeleton;
        let mut missing = vec![];
        for (label, names) in [
            ("role", &required.roles),
            ("socket", &required.sockets),
            ("expression", &required.expressions),
            ("action", &required.actions),
            ("accepts", &required.accepts),
            ("part", &required.parts),
        ] {
            for name in names {
                let ok = match label {
                    "role" => k.roles.contains_key(name),
                    "socket" => k.sockets.contains_key(name),
                    "expression" => k.expressions.contains_key(name),
                    "action" => k.actions.contains_key(name),
                    "accepts" => k.sockets.values().any(|s| s.accepts.contains(name)),
                    _ => c.parts.contains_key(name),
                };
                if !ok {
                    missing.push(json!({"type":label,"name":name}));
                }
            }
        }
        for (key, &[lo, hi]) in &required.fit {
            let value = c.measurements.values.get(key);
            if !value.is_some_and(|x| (lo..=hi).contains(x)) {
                missing.push(json!({"type":"fit","name":key,"value":value}));
            }
        }
        if required.distribute.is_some_and(|v| asset.distribute != v) {
            missing.push(json!({"type":"distribute"}));
        }
        if missing.is_empty() {
            available += 1
        } else if !a.flag("includeRejected") {
            continue;
        }
        let sockets = k
            .sockets
            .iter()
            .filter_map(|(name, s)| {
                s.accepts
                    .iter()
                    .any(|v| required.accepts.contains(v))
                    .then_some(name)
            })
            .collect::<Vec<_>>();
        rows.push(json!({"id":id,"digest":asset.digest,"reference":k.reference,"compatible":missing.is_empty(),
            "missing":missing,"height":c.measurements.values.get("height"),"matchingSockets":sockets,
            "parts":c.parts.keys().collect::<Vec<_>>(),"distribute":asset.distribute}));
    }
    let bind = world::fingerprint(&(
        "models.cast",
        revision,
        &a["requires"],
        a.flag("includeRejected"),
    ));
    let mut result = page(rows, &bind, a)?;
    result["revision"] = json!(revision);
    result["registered"] = json!(registered);
    result["matching"] = json!(available);
    Ok(result)
}
