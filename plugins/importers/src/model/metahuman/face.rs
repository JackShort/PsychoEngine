//! Face controls. The engine drives a face with blend shapes named after
//! the 52 ARKit shapes. A MetaHuman's own shapes are LOD0 correctives that
//! only make sense on top of Epic's joint rig, so they are not expressions.
use super::*;

/// Order of the Live Link Face columns. A pose clip without explicit names
/// is read in this order after one neutral frame.
pub(super) const ARKIT: [&str; 52] = [
    "eyeBlinkLeft", "eyeLookDownLeft", "eyeLookInLeft", "eyeLookOutLeft", "eyeLookUpLeft",
    "eyeSquintLeft", "eyeWideLeft", "eyeBlinkRight", "eyeLookDownRight", "eyeLookInRight",
    "eyeLookOutRight", "eyeLookUpRight", "eyeSquintRight", "eyeWideRight", "jawForward",
    "jawRight", "jawLeft", "jawOpen", "mouthClose", "mouthFunnel", "mouthPucker", "mouthRight",
    "mouthLeft", "mouthSmileLeft", "mouthSmileRight", "mouthFrownLeft", "mouthFrownRight",
    "mouthDimpleLeft", "mouthDimpleRight", "mouthStretchLeft", "mouthStretchRight",
    "mouthRollLower", "mouthRollUpper", "mouthShrugLower", "mouthShrugUpper", "mouthPressLeft",
    "mouthPressRight", "mouthLowerDownLeft", "mouthLowerDownRight", "mouthUpperUpLeft",
    "mouthUpperUpRight", "browDownLeft", "browDownRight", "browInnerUp", "browOuterUpLeft",
    "browOuterUpRight", "cheekPuff", "cheekSquintLeft", "cheekSquintRight", "noseSneerLeft",
    "noseSneerRight", "tongueOut",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Shape {
    /// One of the 52 standard names, however the exporter spelled it.
    Arkit(&'static str),
    /// `head_lod0_mesh__jaw_open`: a corrective from the DNA.
    Corrective,
    Other,
}
fn compact(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}
pub(super) fn classify(name: &str) -> Shape {
    let leaf = name.rsplit([':', '|', '.']).next().unwrap_or(name);
    if let Some((mesh, _)) = leaf.split_once("__") {
        if names::lod(mesh).is_some() {
            return Shape::Corrective;
        }
    }
    let key = compact(leaf);
    let key = key.strip_prefix("ctrlexpressions").unwrap_or(&key);
    for standard in ARKIT {
        let lower = standard.to_ascii_lowercase();
        let short = lower
            .strip_suffix("left")
            .map(|s| format!("{s}l"))
            .or_else(|| lower.strip_suffix("right").map(|s| format!("{s}r")));
        if key == lower || short.as_deref() == Some(key) {
            return Shape::Arkit(standard);
        }
    }
    Shape::Other
}

/// Shapes to read from one mesh, bounded by the per-node target limit.
pub(super) struct Selection {
    pub keep: Vec<String>,
    pub standard: usize,
    pub correctives: usize,
    pub dna_correctives: usize,
    pub dropped: usize,
}
pub(super) fn select(
    shapes: &[String],
    mode: &str,
    dna_shapes: Option<&BTreeSet<String>>,
) -> Selection {
    let mut out = Selection {
        keep: vec![],
        standard: 0,
        correctives: 0,
        dna_correctives: 0,
        dropped: 0,
    };
    let mut dna_keep = vec![];
    let mut rest = vec![];
    for name in shapes {
        match classify(name) {
            Shape::Arkit(_) if mode != "none" => {
                out.standard += 1;
                out.keep.push(name.clone());
            }
            Shape::Corrective => {
                out.correctives += 1;
                if mode != "none" && dna_shapes.is_some_and(|set| set.contains(name)) {
                    out.dna_correctives += 1;
                    dna_keep.push(name.clone());
                } else if mode == "all" {
                    rest.push(name.clone());
                }
            }
            _ if mode != "none" => {
                if dna_shapes.is_some_and(|set| set.contains(name)) {
                    dna_keep.push(name.clone());
                } else {
                    rest.push(name.clone());
                }
            }
            _ => {}
        }
    }
    let room = MAX_MORPH_TARGETS.saturating_sub(out.keep.len());
    out.keep
        .extend(dna_keep.into_iter().chain(rest).take(room));
    out.dropped = shapes.len() - out.keep.len();
    out
}

/// Expression groups for `models.character` and `models.assemble`, and the
/// binding rows that `plugins/character-animation` expects in `profile.face`.
pub(super) fn controls(rig: &Rig) -> (Value, Value, Vec<String>) {
    let mut found = BTreeMap::<&'static str, Vec<(String, String)>>::new();
    for (&node, targets) in &rig.morphs {
        let label = &rig.nodes[node].name;
        let key = if !label.is_empty() && rig.node_index(label) == Some(node) {
            label.clone()
        } else {
            format!("#{node}")
        };
        for t in targets {
            if let Shape::Arkit(standard) = classify(&t.name) {
                found
                    .entry(standard)
                    .or_default()
                    .push((key.clone(), t.name.clone()));
            }
        }
    }
    let rows = |list: &[&str], weight: f32| {
        list.iter()
            .flat_map(|name| found.get(name).into_iter().flatten())
            .map(|(node, target)| json!({"node":node,"target":target,"weight":weight}))
            .collect::<Vec<_>>()
    };
    let mut expressions = serde_json::Map::new();
    for (group, list) in [
        ("blink", &["eyeBlinkLeft", "eyeBlinkRight"][..]),
        ("smile", &["mouthSmileLeft", "mouthSmileRight"]),
        ("frown", &["mouthFrownLeft", "mouthFrownRight"]),
        ("jawOpen", &["jawOpen"]),
        ("browRaise", &["browInnerUp", "browOuterUpLeft", "browOuterUpRight"]),
    ] {
        let controls = rows(list, 1.);
        if !controls.is_empty() {
            expressions.insert(group.into(), json!(controls));
        }
    }
    for name in ARKIT {
        if name != "jawOpen" && found.contains_key(name) {
            expressions.insert(name.into(), json!(rows(&[name], 1.)));
        }
    }
    let mut face = vec![];
    for (group, index, list, gain) in [
        ("mouth", 0, &["jawOpen"][..], 1.),
        ("mouth", 1, &["mouthFunnel", "mouthPucker"], 0.6),
        ("mouth", 2, &["mouthStretchLeft", "mouthStretchRight"], 0.7),
        ("mouth", 3, &["mouthClose"], 1.),
        ("mouth", 3, &["mouthPressLeft", "mouthPressRight"], 0.5),
        ("expression", 0, &["mouthSmileLeft", "mouthSmileRight"], 1.),
        ("expression", 0, &["cheekSquintLeft", "cheekSquintRight"], 0.4),
        ("expression", 1, &["mouthFrownLeft", "mouthFrownRight"], 1.),
        ("expression", 2, &["browInnerUp", "browOuterUpLeft", "browOuterUpRight"], 1.),
        ("expression", 3, &["eyeSquintLeft", "eyeSquintRight"], 1.),
        ("eyes", 0, &["eyeBlinkLeft"], 1.),
        ("eyes", 1, &["eyeBlinkRight"], 1.),
    ] {
        for name in list {
            for (node, target) in found.get(name).into_iter().flatten() {
                face.push(json!({"group":group,"index":index,"node":node,"target":target,"gain":gain}));
            }
        }
    }
    let missing = ARKIT
        .iter()
        .filter(|name| !found.contains_key(**name))
        .map(|s| s.to_string())
        .collect();
    (Value::Object(expressions), json!(face), missing)
}

#[derive(Clone)]
pub(super) struct Poses {
    pub clip: String,
    pub names: Vec<String>,
    pub fps: f32,
    pub neutral: bool,
    pub keep: bool,
}
impl Poses {
    /// `true` picks a clip named for ARKit or face poses. An object names
    /// the clip and may list one pose name per frame after the neutral one.
    pub fn resolve(option: Option<&Value>, clips: &[String]) -> Result<Option<Self>> {
        let guess = || {
            clips
                .iter()
                .find(|c| {
                    let lower = c.to_ascii_lowercase();
                    lower.contains("arkit") || lower.contains("facepose")
                })
                .cloned()
        };
        let standard = || ARKIT.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut poses = Self {
            clip: String::new(),
            names: standard(),
            fps: 30.,
            neutral: true,
            keep: false,
        };
        match option {
            Some(Value::Bool(false)) => return Ok(None),
            None | Some(Value::Bool(true)) => {
                let Some(clip) = guess() else {
                    ensure!(
                        option.is_none(),
                        "metahuman.poses found no clip named for ARKit or face poses. Name it with poses.clip"
                    );
                    return Ok(None);
                };
                poses.clip = clip;
            }
            Some(v) => {
                ensure!(
                    v.as_object().is_some_and(|o| o
                        .keys()
                        .all(|k| matches!(k.as_str(), "clip" | "names" | "fps" | "neutral" | "keep"))),
                    "metahuman.poses accepts clip, names, fps, neutral and keep"
                );
                poses.clip = match v.opt("clip") {
                    Some(name) => name.to_string(),
                    None => guess().context("metahuman.poses needs clip")?,
                };
                if let Some(list) = v.get("names") {
                    poses.names = serde_json::from_value(list.clone())
                        .context("metahuman.poses.names must be a list of names")?;
                }
                if let Some(rate) = v.get("fps") {
                    poses.fps = rate.as_f64().context("metahuman.poses.fps must be a number")? as f32;
                }
                if let Some(flag) = v.get("neutral") {
                    poses.neutral = flag.as_bool().context("metahuman.poses.neutral must be a boolean")?;
                }
                poses.keep = v.flag("keep");
            }
        }
        ensure!(
            clips.contains(&poses.clip),
            "pose clip {} is not in the export. Clips: {:?}",
            poses.clip,
            &clips[..clips.len().min(24)]
        );
        ensure!(
            (1..=MAX_MORPH_TARGETS).contains(&poses.names.len())
                && (1.0..=120.).contains(&poses.fps)
                && poses
                    .names
                    .iter()
                    .all(|n| !n.is_empty() && n.len() <= 64 && !n.starts_with('#'))
                && poses.names.iter().collect::<BTreeSet<_>>().len() == poses.names.len(),
            "metahuman.poses needs 1..256 unique names and fps in 1..120"
        );
        Ok(Some(poses))
    }
}

/// Skinned positions of every vertex at each pose, taken before the face
/// joints are collapsed. `None` for pieces no pose moves.
pub(super) struct Sampled {
    pub length: f32,
    /// Movement below this is float noise and is not stored.
    pub tolerance: f32,
    pub frames: usize,
    pub pieces: Vec<Option<Vec<Vec<Vec3>>>>,
}
fn skinned(p: &RawPiece, pose: &Pose) -> Vec<Vec3> {
    let node = p.node.map_or(Mat4::IDENTITY, |i| pose.world[i]);
    (0..p.vertices.len())
        .map(|i| {
            let v = &p.vertices[i];
            let x = p.position(i, pose);
            match p.skin {
                Some(skin) => v
                    .joints
                    .iter()
                    .zip(v.weights)
                    .filter(|(_, w)| *w > 0)
                    .map(|(&j, w)| {
                        pose.joints[pose.starts[skin] + j as usize].transform_point3(x)
                            * (w as f32 / 255.)
                    })
                    .sum(),
                None => node.transform_point3(x),
            }
        })
        .collect()
}
pub(super) fn sample(source: &Source, poses: &Poses) -> Result<Sampled> {
    let clip = source
        .rig
        .clip_index(&poses.clip)
        .with_context(|| format!("pose clip {} has no animated joints", poses.clip))?;
    let length = source.rig.clips[clip].length;
    let mut pose = Pose::default();
    source.rig.sample(&source.keys, None, 0., false, &mut pose);
    let rest = source.pieces.iter().map(|p| skinned(p, &pose)).collect::<Vec<_>>();
    let extent = rest
        .iter()
        .flatten()
        .fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(lo, hi), p| {
            (lo.min(*p), hi.max(*p))
        });
    let tolerance = (extent.1 - extent.0).max_element().max(1e-6) * 2e-5;
    let first = if poses.neutral { 1 } else { 0 };
    let frames = poses
        .names
        .len()
        .min(((length * poses.fps).round() as usize + 1).saturating_sub(first));
    let mut pieces = vec![None; source.pieces.len()];
    for k in 0..frames {
        let time = ((k + first) as f32 / poses.fps).min(length);
        source
            .rig
            .sample(&source.keys, Some(clip), time, false, &mut pose);
        for (i, p) in source.pieces.iter().enumerate() {
            let at = skinned(p, &pose);
            let moved = at
                .iter()
                .zip(&rest[i])
                .any(|(a, b)| a.distance(*b) > tolerance);
            if moved || pieces[i].is_some() {
                let rows = pieces[i].get_or_insert_with(|| vec![rest[i].clone(); k]);
                rows.push(if moved { at } else { rest[i].clone() });
            }
        }
    }
    for (rows, base) in pieces.iter_mut().zip(&rest) {
        if let Some(rows) = rows {
            rows.resize(frames, base.clone());
        }
    }
    Ok(Sampled {
        length,
        tolerance,
        frames,
        pieces,
    })
}

fn normals(p: &RawPiece, at: impl Fn(usize) -> Vec3) -> Vec<Vec3> {
    let mut out = vec![Vec3::ZERO; p.vertices.len()];
    for t in p.indices.chunks_exact(3) {
        let [a, b, c] = [t[0], t[1], t[2]].map(|x| x as usize);
        let n = (at(b) - at(a)).cross(at(c) - at(a));
        for i in [a, b, c] {
            out[i] += n;
        }
    }
    out
}

/// Turn sampled poses into blend shapes on the collapsed skin. A delta is
/// stored in bind space, where the engine adds it before skinning.
pub(super) fn bake(source: &mut Source, poses: &Poses, sampled: &Sampled) -> Result<Value> {
    let mut pose = Pose::default();
    source.rig.sample(&source.keys, None, 0., false, &mut pose);
    // Every piece of a node shares that node's target list.
    let mut by_node = BTreeMap::<usize, Vec<usize>>::new();
    for (i, p) in source.pieces.iter().enumerate() {
        if let Some(node) = p.node {
            by_node.entry(node).or_default().push(i);
        }
    }
    let mut rows = vec![];
    let mut empty = (0..sampled.frames).collect::<BTreeSet<_>>();
    let mut replaced = 0;
    for (node, list) in by_node {
        if list.iter().all(|&i| sampled.pieces[i].is_none()) {
            continue;
        }
        let mut targets = vec![vec![]; list.len()];
        let mut used = vec![false; sampled.frames];
        for (slot, &i) in list.iter().enumerate() {
            let p = &source.pieces[i];
            let inverse = (0..p.vertices.len())
                .map(|k| {
                    let v = &p.vertices[k];
                    let m = match p.skin {
                        Some(skin) => v
                            .joints
                            .iter()
                            .zip(v.weights)
                            .filter(|(_, w)| *w > 0)
                            .fold(Mat4::ZERO, |sum, (&j, w)| {
                                sum + pose.joints[pose.starts[skin] + j as usize] * (w as f32 / 255.)
                            }),
                        None => pose.world[node],
                    };
                    ensure!(m.determinant().abs() > 1e-20, "singular bind transform on a face vertex");
                    Ok(m.inverse())
                })
                .collect::<Result<Vec<_>>>()?;
            let scale = inverse
                .iter()
                .map(|m| 1. / m.determinant().abs().cbrt())
                .collect::<Vec<_>>();
            let base = |k: usize| Vec3::from_array(p.vertices[k].pos);
            let flat = normals(p, base);
            for frame in 0..sampled.frames {
                let mut row = vec![RawDelta::default(); p.vertices.len()];
                if let Some(points) = &sampled.pieces[i] {
                    let mut moved = false;
                    for (k, d) in row.iter_mut().enumerate() {
                        let offset = inverse[k].transform_point3(points[frame][k]) - base(k);
                        ensure!(offset.is_finite(), "nonfinite baked pose");
                        // Bind space can be scaled against the scene.
                        if offset.length() * scale[k] > sampled.tolerance {
                            d.position = offset;
                            moved = true;
                        }
                    }
                    if moved {
                        used[frame] = true;
                        let bent = normals(p, |k| base(k) + row[k].position);
                        for ((d, a), b) in row.iter_mut().zip(&flat).zip(&bent) {
                            if d.position.length_squared() > 0. || a.angle_between(*b) > 1e-4 {
                                d.normal = b.normalize_or(Vec3::Y) - a.normalize_or(Vec3::Y);
                            }
                        }
                    }
                }
                targets[slot].push(row);
            }
        }
        let keep = (0..sampled.frames).filter(|&f| used[f]).collect::<Vec<_>>();
        if keep.is_empty() {
            continue;
        }
        for (slot, &i) in list.iter().enumerate() {
            let mut all = std::mem::take(&mut targets[slot]);
            source.pieces[i].targets = keep.iter().map(|&f| std::mem::take(&mut all[f])).collect();
        }
        // Weight tracks of the shapes being replaced no longer have a target.
        if let Some(old) = source.rig.morphs.remove(&node) {
            replaced += old.len();
            for clip in &mut source.rig.clips {
                clip.channels
                    .retain(|c| c.node != node || !matches!(c.path, Path::Weights(_)));
            }
            source.rig.clips.retain(|c| !c.channels.is_empty());
        }
        source.register_morphs(node, keep.iter().map(|&f| (poses.names[f].as_str(), 0.)))?;
        for f in &keep {
            empty.remove(f);
        }
        rows.push(json!({"node":source.rig.nodes[node].name,"poses":keep.len(),
            "vertices":list.iter().map(|&i| source.pieces[i].vertices.len()).sum::<usize>()}));
    }
    Ok(json!({"clip":poses.clip,"fps":poses.fps,"seconds":sampled.length,"frames":sampled.frames,
        "requested":poses.names.len(),"nodes":rows,"replacedShapes":replaced,
        "emptyPoses":empty.iter().map(|&f| &poses.names[f]).collect::<Vec<_>>()}))
}
