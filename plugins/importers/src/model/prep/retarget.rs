//! Transfer world-space rotation deltas from the source reference pose to
//! the destination bind pose. Only an optional designated root translates.
use super::*;
use art::Mat3;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AuthoredClip {
    name: String,
    seconds: Option<f32>,
    channels: Vec<AuthoredChannel>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AuthoredChannel {
    node: String,
    path: String,
    curve: Option<String>,
    times: Vec<f32>,
    values: Vec<Vec<f32>>,
}
pub(super) fn author(target: &mut Source, value: &Value) -> Result<Value> {
    let list: Vec<AuthoredClip> = serde_json::from_value(value.clone())?;
    ensure!(
        !list.is_empty() && target.rig.clips.len() + list.len() <= MAX_CLIPS,
        "provide clips within the {MAX_CLIPS}-clip limit"
    );
    let mut report = vec![];
    for c in list {
        ensure!(
            target.rig.clip_index(&c.name).is_none(),
            "duplicate clip name {}",
            c.name
        );
        let mut clip = Clip {
            name: c.name,
            length: c.seconds.unwrap_or(0.),
            channels: vec![],
        };
        for ch in c.channels {
            let node = target
                .rig
                .node_index(&ch.node)
                .with_context(|| format!("unknown or ambiguous node {}", ch.node))?;
            let path = match ch.path.as_str() {
                "translation" => Path::Translation,
                "rotation" => Path::Rotation,
                "scale" => Path::Scale,
                "weights" => Path::Weights(0),
                _ => bail!("choose translation, rotation, scale or weights"),
            };
            let curve = match ch.curve.as_deref().unwrap_or("linear") {
                "step" => Curve::Step,
                "linear" => Curve::Linear,
                "cubic" => Curve::Cubic,
                _ => bail!("choose linear, step or cubic interpolation"),
            };
            let stride = if curve == Curve::Cubic { 3 } else { 1 };
            ensure!(
                !ch.times.is_empty() && ch.values.len() == ch.times.len() * stride,
                "provide one value per key or three records (in, value, out) for each cubic key"
            );
            ensure!(
                target.keys.len() + ch.values.len() <= NATIVE_MAX_KEYS,
                "animation key budget exceeded"
            );
            if path == Path::Weights(0) {
                let width = target
                    .rig
                    .morphs
                    .get(&node)
                    .context("weights require a node with morph targets")?
                    .len();
                ensure!(
                    ch.values.iter().all(|row| row.len() == width),
                    "expected one weight per node target"
                );
                ensure!(
                    c.seconds.is_none_or(|t| ch.times.iter().all(|&s| s <= t)),
                    "weight key exceeds clip length"
                );
                let values = ch.values.into_iter().flatten().collect::<Vec<_>>();
                target.weight_track(&mut clip, node, curve, &ch.times, &values)?;
                continue;
            }
            clip.channels.push(Channel {
                node,
                path,
                curve,
                first: target.keys.len() as u32,
                count: ch.times.len() as u32,
            });
            for (i, v) in ch.values.iter().enumerate() {
                ensure!(
                    v.len() == if path == Path::Rotation { 4 } else { 3 }
                        && v.iter().all(|x| x.abs() <= 100_000.),
                    "invalid TRS value"
                );
                let mut value = [0.; 4];
                value[..v.len()].copy_from_slice(v);
                if path == Path::Rotation && i % stride == stride / 2 {
                    let q = Quat::from_array(value);
                    ensure!(q.length_squared() > 1e-10, "zero rotation quaternion");
                    value = q.normalize().to_array();
                }
                let time = ch.times[i / stride];
                if c.seconds.is_none() {
                    clip.length = clip.length.max(time);
                }
                target.keys.push(Key { time, value });
            }
        }
        report.push(json!({"name":clip.name,"seconds":clip.length,"channels":clip.channels.len()}));
        target.rig.clips.push(clip);
    }
    target
        .rig
        .validate(&target.keys)
        .map_err(anyhow::Error::msg)?;
    Ok(Value::Array(report))
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Options {
    source: String,
    prefix: String,
    map: BTreeMap<String, Option<String>>,
    clips: Option<Vec<String>>,
    fps: u32,
    root: Option<String>,
    translation: bool,
    scale: Option<f32>,
    strict: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            source: String::new(),
            prefix: String::new(),
            map: Default::default(),
            clips: None,
            fps: 30,
            root: None,
            translation: true,
            scale: None,
            strict: false,
        }
    }
}

pub(in super::super) fn canonical(s: &str) -> String {
    let suffix = s.rsplit([':', '|']).next().unwrap_or(s);
    let mut name = suffix
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>();
    for prefix in ["mixamorig", "bip001", "bip01"] {
        name = name.trim_start_matches(prefix).to_string();
    }
    let mut side = String::new();
    for (long, short) in [("left", "l"), ("right", "r")] {
        if let Some(trimmed) = name.strip_prefix(long).or_else(|| name.strip_suffix(long)) {
            side = short.to_owned();
            name = trimmed.into();
            break;
        }
        let lower = suffix.to_ascii_lowercase();
        if ['.', '_', '-']
            .iter()
            .any(|c| lower.ends_with(&format!("{c}{short}")))
        {
            side = short.to_owned();
            name.pop();
            break;
        }
        if ['.', '_', '-']
            .iter()
            .any(|c| lower.starts_with(&format!("{short}{c}")))
        {
            side = short.to_owned();
            name.remove(0);
            break;
        }
    }
    let part = match name.as_str() {
        "hips" | "hip" | "pelvis" => "pelvis",
        "spine" | "spine01" => "spine",
        "chest" | "spine1" | "spine02" => "chest",
        "neck" | "neck01" => "neck",
        "upperarm" | "arm" | "humerus" => "upperarm",
        "forearm" | "lowerarm" | "elbow" => "lowerarm",
        "clavicle" | "shoulder" => "clavicle",
        "hand" | "wrist" => "hand",
        "upleg" | "thigh" | "upperleg" => "thigh",
        "shin" | "leg" | "lowerleg" | "calf" => "calf",
        "ankle" | "foot" => "foot",
        "toebase" | "toe" => "toe",
        other => other,
    };
    format!("{part}{side}")
}
fn rotation(m: Mat4) -> Result<Quat> {
    let right = m.x_axis.truncate() * m.determinant().signum();
    let x = right.try_normalize().context("singular bone basis")?;
    let z = x
        .cross(m.y_axis.truncate())
        .try_normalize()
        .context("singular bone basis")?;
    Ok(Quat::from_mat3(&Mat3::from_cols(x, z.cross(x), z)).normalize())
}
fn joint_nodes(rig: &Rig) -> BTreeSet<usize> {
    if rig.skins.is_empty() {
        return (0..rig.nodes.len()).collect();
    }
    rig.skins
        .iter()
        .flat_map(|s| s.joints.iter().copied())
        .collect()
}
struct Mapping {
    links: BTreeMap<usize, usize>,
    root: Option<usize>,
    unmatched: Vec<String>,
}
fn map_rigs(src: &Rig, dst: &Rig, opt: &Options) -> Result<Mapping> {
    let mut links = BTreeMap::new();
    let mut explicit = BTreeSet::new();
    for (s, d) in &opt.map {
        let i = src
            .node_index(s)
            .with_context(|| format!("unknown or ambiguous source bone {s}"))?;
        ensure!(explicit.insert(i), "duplicate source joint");
        let Some(name) = d else { continue };
        let j = dst
            .node_index(name)
            .with_context(|| format!("unknown or ambiguous target bone {name}"))?;
        ensure!(
            dst.nodes[j].matrix.is_none() && links.insert(j, i).is_none(),
            "invalid or duplicate TRS target {name}"
        );
    }
    let mut canonical_targets = BTreeMap::<String, Vec<usize>>::new();
    let allowed = joint_nodes(dst);
    for &n in &allowed {
        if dst.nodes[n].matrix.is_none() {
            canonical_targets
                .entry(canonical(&dst.nodes[n].name))
                .or_default()
                .push(n);
        }
    }
    let mut unmatched = vec![];
    for n in joint_nodes(src) {
        if explicit.contains(&n) {
            continue;
        }
        let label = &src.nodes[n].name;
        let candidates = canonical_targets.get(&canonical(label));
        let target = dst
            .node_index(label)
            .filter(|k| allowed.contains(k) && dst.nodes[*k].matrix.is_none())
            .or_else(|| {
                candidates
                    .filter(|ids| ids.len() == 1 && !label.is_empty())
                    .map(|ids| ids[0])
            });
        if let Some(to) = target.filter(|k| !links.contains_key(k)) {
            links.insert(to, n);
        } else {
            unmatched.push(label.clone());
        }
    }
    if links.is_empty() || opt.strict && !unmatched.is_empty() {
        return fault(
            "incompatible_rig",
            "No complete bone mapping for retargeting. Supply retarget.map from source to target names",
            json!({"matched":links.len(),"unmatched":unmatched.iter().take(64).collect::<Vec<_>>()}),
        );
    }
    let root = if !opt.translation {
        None
    } else if let Some(name) = &opt.root {
        let node = src
            .node_index(name)
            .context("retarget.root must name a source bone")?;
        Some(
            *links
                .iter()
                .find(|(_, s)| **s == node)
                .context("retarget.root must map to the target skeleton")?
                .0,
        )
    } else {
        links
            .iter()
            .find(|(_, s)| canonical(&src.nodes[**s].name) == "pelvis")
            .or_else(|| links.first_key_value())
            .map(|(&j, _)| j)
    };
    Ok(Mapping {
        links,
        root,
        unmatched,
    })
}

struct MorphMap {
    to: usize,
    from: usize,
    indices: Vec<Option<usize>>,
}

/// Shape channels follow explicit node mappings or unique, exact mesh names.
/// Never couple offsets by ordinal across two unrelated facial rigs.
fn shape_map(src: &Rig, dst: &Rig, opt: &Options) -> Result<(Vec<MorphMap>, usize)> {
    let mut used = BTreeSet::new();
    let mut links = Vec::new();
    let mut skipped = 0;
    for (&from, source) in &src.morphs {
        let name = &src.nodes[from].name;
        let explicit = opt
            .map
            .iter()
            .find(|(s, _)| src.node_index(s) == Some(from));
        let to = match explicit {
            Some((_, None)) => continue,
            Some((_, Some(t))) => dst.node_index(t),
            None if !name.is_empty() && src.node_index(name) == Some(from) => dst.node_index(name),
            _ => None,
        };
        let Some(to) = to.filter(|i| dst.morphs.contains_key(i)) else {
            skipped += source.len();
            continue;
        };
        let indices = dst.morphs[&to]
            .iter()
            .map(|t| source.iter().position(|s| s.name == t.name))
            .collect::<Vec<_>>();
        let matched = indices.iter().flatten().count();
        skipped += source.len() - matched;
        if matched == 0 {
            continue;
        }
        ensure!(
            used.insert(to),
            "multiple source shape tracks map to one target mesh"
        );
        links.push(MorphMap { to, from, indices });
    }
    ensure!(
        !opt.strict || skipped == 0,
        "{skipped} blend shapes have no matching target"
    );
    Ok((links, skipped))
}

pub(super) fn transfer(
    target: &mut Source,
    package: Package,
    source: &Asset,
    value: &Value,
    inherited: &mut Value,
) -> Result<Value> {
    let opt: Options = serde_json::from_value(value.clone())?;
    ensure!(
        !opt.source.is_empty() && (1..=120).contains(&opt.fps),
        "choose a source asset and fps 1..120"
    );
    let src = &package.imported;
    let rig = &src.model.rig;
    ensure!(
        !rig.clips.is_empty(),
        "no animation clips in the retarget source"
    );
    let map = map_rigs(rig, &target.rig, &opt)?;
    let (shape_links, skipped) = shape_map(rig, &target.rig, &opt)?;
    if let Some(names) = &opt.clips {
        ensure!(
            !names.is_empty() && names.iter().all(|n| rig.clip_index(n).is_some()),
            "retarget.clips needs names from the source"
        );
    }
    let xf = correction(&src.model);
    let dst_xf = target.basis.unwrap_or(Mat4::IDENTITY);
    let mut source_bind = Pose::default();
    let mut target_bind = Pose::default();
    let mut sample = Pose::default();
    rig.sample(&src.stream.keys, None, 0., false, &mut source_bind);
    target
        .rig
        .sample(&target.keys, None, 0., false, &mut target_bind);
    let (lo, hi) = bounds(src, &source_bind, true);
    let (_, low, high) = target.fits(&Value::Null)?;
    let ratio = opt
        .scale
        .unwrap_or_else(|| (high - low).max_element() / (hi - lo).max_element().max(1e-6));
    ensure!(
        (0.0001..=10_000.).contains(&ratio),
        "retarget scale out of range"
    );
    let mut corrections = BTreeMap::new();
    let mut pairs = vec![];
    for (&j, &i) in &map.links {
        let src_rest = xf * source_bind.world[i];
        let dst_rest = dst_xf * target_bind.world[j];
        let q = rotation(src_rest)?.conjugate() * rotation(dst_rest)?;
        corrections.insert(
            j,
            (q, src_rest.w_axis.truncate(), dst_rest.w_axis.truncate()),
        );
        pairs.push(
            json!({"source":rig.nodes[i].name,"target":target.rig.nodes[j].name,"from":i,"to":j}),
        );
    }
    let mut clips = vec![];
    let mut operations = 0usize;
    for (index, c) in rig.clips.iter().enumerate() {
        if opt
            .clips
            .as_ref()
            .is_some_and(|names| !names.contains(&c.name))
        {
            continue;
        }
        let steps = (c.length * opt.fps as f32).ceil() as usize;
        let weight_nodes = c
            .channels
            .iter()
            .filter(|ch| matches!(ch.path, Path::Weights(_)))
            .map(|ch| ch.node)
            .collect::<BTreeSet<_>>();
        let mut shapes = shape_links
            .iter()
            .filter(|m| weight_nodes.contains(&m.from))
            .map(|m| (m, Vec::new()))
            .collect::<Vec<_>>();
        let packed = shapes
            .iter()
            .map(|(m, _)| m.indices.len().div_ceil(4))
            .sum::<usize>();
        operations += (steps + 1)
            * (rig.nodes.len() + target.rig.nodes.len() + rig.morph_count() + packed * 4);
        ensure!(
            steps <= 65_536
                && operations <= 256_000_000
                && target.keys.len() + (steps + 1) * (map.links.len() + 1 + packed) <= NATIVE_MAX_KEYS,
            "retarget sampling budget exceeded. Select fewer clips or a lower fps"
        );
        let name = target.clip_name(&format!("{}{}", opt.prefix, c.name));
        let mut clip = Clip {
            name: name.clone(),
            length: c.length,
            channels: vec![],
        };
        let mut rotations = map
            .links
            .keys()
            .map(|&i| (i, Vec::<Key>::with_capacity(steps + 1)))
            .collect::<BTreeMap<_, _>>();
        let mut translations = vec![];
        let mut times = Vec::new();
        let mut out = Vec::with_capacity(target.rig.nodes.len());
        for step in 0..=steps {
            let time = step as f32 / (steps.max(1) as f32) * c.length;
            rig.sample(&src.stream.keys, Some(index), time, false, &mut sample);
            if !shapes.is_empty() {
                times.push(time);
            }
            for (m, values) in &mut shapes {
                let to = &target.rig.morphs[&m.to];
                let from = &sample.morphs[&m.from];
                values.extend(
                    m.indices
                        .iter()
                        .enumerate()
                        .map(|(t, s)| s.map_or(to[t].weight, |j| from[j])),
                );
            }
            out.clear();
            for (j, node) in target.rig.nodes.iter().enumerate() {
                let parent = node.parent.map_or(dst_xf, |p| out[p]);
                let mut local = node.rest;
                if let Some(&i) = map.links.get(&j) {
                    let current = xf * sample.world[i];
                    let (correction, from, to) = corrections[&j];
                    let mut q = (rotation(parent)?.conjugate() * rotation(current)? * correction)
                        .normalize();
                    let values = rotations.get_mut(&j).unwrap();
                    if values
                        .last()
                        .is_some_and(|last| Quat::from_array(last.value).dot(q) < 0.)
                    {
                        q = -q;
                    }
                    local.rotation = q.to_array();
                    values.push(Key {
                        time,
                        value: local.rotation,
                    });
                    if Some(j) == map.root {
                        let delta = current.w_axis.truncate() - from;
                        let translation = parent.inverse().transform_point3(to + delta * ratio);
                        ensure!(translation.is_finite(), "invalid retargeted root");
                        local.translation = translation.to_array();
                        translations.push(Key {
                            time,
                            value: translation.extend(0.).to_array(),
                        });
                    }
                }
                out.push(
                    parent
                        * node
                            .matrix
                            .as_ref()
                            .map_or_else(|| local.matrix(), Mat4::from_cols_array),
                );
            }
        }
        let mut channel = |node, path, mut keys: Vec<Key>| {
            if keys.iter().all(|k| k.value == keys[0].value) {
                keys.truncate(1);
            }
            clip.channels.push(Channel {
                node,
                path,
                curve: Curve::Linear,
                first: target.keys.len() as u32,
                count: keys.len() as u32,
            });
            target.keys.extend(keys);
        };
        for (node, values) in rotations {
            channel(node, Path::Rotation, values);
        }
        if let Some(root) = map.root {
            channel(root, Path::Translation, translations);
        }
        for (m, values) in shapes {
            target.weight_track(&mut clip, m.to, Curve::Linear, &times, &values)?;
        }
        if let Some(t) = source.settings["motion"].get(&c.name) {
            let mut track: world::visual::MotionClip = serde_json::from_value(t.clone())?;
            // A transferred motion must use target landmarks and contacts.
            track.locomotion = None;
            if opt.translation {
                for v in &mut track.root {
                    for axis in v {
                        *axis *= ratio;
                    }
                }
            } else {
                track.root.clear();
            }
            inherited[&name] = json!(track);
        }
        clips.push(
            json!({"source":c.name,"name":name,"seconds":c.length,"channels":clip.channels.len()}),
        );
        target.rig.clips.push(clip);
    }
    target
        .rig
        .validate(&target.keys)
        .map_err(anyhow::Error::msg)?;
    Ok(
        json!({"source":opt.source,"mapping":pairs,"unmatched":map.unmatched,"clips":clips,"fps":opt.fps,
        "translationRoot":map.root,"scale":ratio,"morphNodes":shape_links.len(),"unmatchedMorphs":skipped}),
    )
}
