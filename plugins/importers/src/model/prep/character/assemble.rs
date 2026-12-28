//! Reversibly assemble by immutable source identity. Authoring always starts
//! from the original body, so removing a slot restores any hidden regions
//! and eliminates its textures, credit dependencies and geometry.
use super::*;

fn recipe(p: &Project, name: &str, a: &Value) -> Result<(String, Profile, BTreeMap<String, Slot>)> {
    let asset = p
        .assets
        .get(id(name)?)
        .context("unknown character source")?;
    let mut slots = BTreeMap::new();
    let mut profile = Profile::default();
    let mut body = name.to_owned();
    if let Some(c) = record(asset)? {
        ensure!(
            p.assets
                .get(&c.body)
                .is_some_and(|x| x.digest == c.body_digest),
            "original body {} is missing or changed. Choose the new body as source",
            c.body
        );
        body = c.body;
        profile = c.profile;
        for (key, part) in c.parts {
            if a["parts"].get(&key).is_some() {
                continue;
            }
            ensure!(
                p.assets
                    .get(&part.choice.asset)
                    .is_some_and(|x| x.digest == part.digest),
                "source of slot {key} is missing or changed. Supply a new choice or null for that slot"
            );
            slots.insert(
                key,
                Slot {
                    options: vec![part.choice],
                    optional: false,
                },
            );
        }
    }
    if let Some(settings) = a.get("profile") {
        profile = serde_json::from_value(settings.clone())?
    }
    if let Some(edits) = a.get("parts") {
        for (key, value) in edits
            .as_object()
            .context("parts must map slot IDs to choices")?
        {
            id(key)?;
            if value.is_null() {
                slots.remove(key);
                continue;
            }
            let slot = if value.get("options").is_some() {
                serde_json::from_value(value.clone())?
            } else {
                Slot {
                    options: vec![serde_json::from_value(value.clone())?],
                    optional: false,
                }
            };
            ensure!(
                !slot.options.is_empty(),
                "slot {key} needs at least one choice"
            );
            slots.insert(key.clone(), slot);
        }
    }
    ensure!(
        slots.len() <= MAX_SLOTS
            && slots.values().map(|s| s.options.len()).sum::<usize>() <= MAX_OPTIONS,
        "at most {MAX_SLOTS} slots and {MAX_OPTIONS} candidates"
    );
    Ok((body, profile, slots))
}

struct PairReader<'a> {
    imported: &'a Imported,
    lookup: Vec<u32>,
}
impl<'a> PairReader<'a> {
    fn new(imported: &'a Imported) -> Self {
        let length = imported
            .stream
            .vertices
            .len()
            .max(imported.detail.vertices.len());
        Self {
            imported,
            lookup: vec![u32::MAX; length],
        }
    }
    fn read(&mut self, i: usize) -> [RawPiece; 2] {
        let high = self.imported.model.detail.is_some();
        let fine = raw_piece(self.imported, high, i, &mut self.lookup);
        let low = if high {
            raw_piece(self.imported, false, i, &mut self.lookup)
        } else {
            fine.clone()
        };
        [low, fine]
    }
}

struct OptionData {
    pieces: Vec<[RawPiece; 2]>,
    morphs: MorphGroups,
    clips: socket_clips::Tracks,
    maps: Vec<Vec<u8>>,
    selected: Selected,
    hide: BTreeSet<usize>,
}
struct Body<'a> {
    profile: &'a Profile,
    imported: &'a Imported,
    rest: &'a Pose,
    skeleton: &'a Skeleton,
    measurements: &'a Measures,
}
impl Body<'_> {
    #[allow(clippy::too_many_arguments)]
    fn test(
        &self,
        root: &DiskPath,
        project: &Project,
        asset: &Asset,
        part: &Part,
        capacity:&socket_clips::Capacity,
        trials: &mut fitting::Trials,
        budget: &mut usize,
    ) -> Result<OptionData> {
        if let Some(reference) = &part.reference {
            ensure!(
                reference == &self.skeleton.reference,
                "different reference skeleton"
            );
        }
        ensure!(
            part.tolerance.is_finite() && (0.0..=1.0).contains(&part.tolerance),
            "fit tolerance must be in 0..1 m"
        );
        for (key, &[lo, hi]) in &part.fit {
            ensure!(
                lo <= hi && lo.is_finite() && hi.is_finite(),
                "invalid fit interval for {key}"
            );
            let value = self
                .measurements
                .values
                .get(key)
                .with_context(|| format!("unavailable measurement {key}"))?;
            ensure!(
                (lo..=hi).contains(value),
                "{key} {value:.5} m outside [{lo}, {hi}]"
            );
        }
        let mut hide = BTreeSet::new();
        for region in &part.hide {
            let pieces = self
                .profile
                .regions
                .get(region)
                .with_context(|| format!("unknown region {region}"))?;
            hide.extend(pieces.iter().copied());
        }
        let socket = part
            .socket
            .as_ref()
            .map(|name| {
                let socket = self
                    .skeleton
                    .sockets
                    .get(name)
                    .with_context(|| format!("unavailable socket {name}"))?;
                ensure!(
                    socket.accepts.is_empty()
                        || part
                            .kind
                            .as_ref()
                            .is_some_and(|t| socket.accepts.contains(t)),
                    "socket {name} accepts {}",
                    socket.accepts.join(", ")
                );
                ensure!(
                    part.map.is_empty(),
                    "joint maps apply only to skinned outfits"
                );
                Ok::<_, anyhow::Error>(socket)
            })
            .transpose()?;
        if let Some(kind) = &part.kind {
            id(kind)?;
        }
        let scale = Vec3::from_array(part.scale);
        let translation = Vec3::from_array(part.translation);
        ensure!(
            scale.is_finite()
                && scale.min_element() >= 1e-4
                && scale.max_element() <= 1e4
                && translation.is_finite()
                && translation.abs().max_element() <= 1000.,
            "invalid part placement"
        );
        let place =
            Mat4::from_scale_rotation_translation(scale, rotation(part.rotation)?, translation);
        let package = load(root, asset)?;
        let donor = &package.imported;
        let piece_count = donor.model.pieces.len();
        let list = part
            .pieces
            .clone()
            .unwrap_or_else(|| (0..piece_count).collect());
        ensure!(
            valid_set(&list, piece_count),
            "select unique existing donor pieces"
        );
        let mut pair = PairReader::new(donor);
        let mut pieces = Vec::with_capacity(list.len());
        let mut morphs = MorphGroups::new();
        let mut pose = Pose::default();
        let mut alignment = if let Some(socket) = socket {
            donor
                .model
                .rig
                .sample(&donor.stream.keys, None, 0., false, &mut pose);
            let xf = place * correction(&donor.model);
            for i in list {
                let mut raw = pair.read(i);
                for p in &mut raw {
                    ensure!(
                        p.skin.is_none(),
                        "a socket needs rigid geometry. Omit socket to bind a weighted outfit"
                    );
                    let node = p.node.map_or(Mat4::IDENTITY, |n| pose.world[n]);
                    p.bake(xf * node)?;
                    if p.targets.is_empty() {
                        p.node = Some(socket.node);
                    } else {
                        let src = p.node.context("facial controls need a named morph node")?;
                        morphs
                            .entry(src)
                            .or_insert_with(|| donor.model.rig.morphs[&src].clone());
                    }
                }
                pieces.push(raw);
            }
            json!({"mode":"socket","node":socket.node,"parent":socket.parent,"placement":place.to_cols_array()})
        } else {
            let mut fit =
                outfit::Fit::new(self.imported, self.rest, self.skeleton, donor, place, part)?;
            for i in list {
                let mut raw = pair.read(i);
                fit.bind(&mut raw)?;
                pieces.push(raw);
            }
            fit.finish()?
        };
        let clips=capacity.select(donor,part,&morphs)?;
        if !part.clips.is_empty(){alignment["clips"]=json!(part.clips);}
        if let Some(limit) = part.max_crossing_triangles {
            alignment["bindFit"] = trials.check(
                self.imported,
                self.rest,
                &hide,
                &pieces,
                socket.map(|s| (&pose, s.node)),
                limit,
            )?;
        }
        let mut choice = part.clone();
        let mut maps = package.maps;
        if let Some(style) = &mut choice.material {
            style.apply(
                root,
                project,
                &mut maps,
                pieces.iter_mut().flatten(),
                budget,
            )?;
        }
        let selected = Selected {
            choice,
            digest: asset.digest.clone(),
            pieces: vec![],
            ignored_clips: donor.model.rig.clips.len()-part.clips.len(),
            alignment,
        };
        Ok(OptionData {
            selected,
            morphs,
            clips,
            pieces,
            maps,
            hide,
        })
    }
}

fn append_pair(source: &mut Source, [low, high]: [RawPiece; 2]) -> Result<usize> {
    let i = source.pieces.len();
    source.add(high)?;
    // Already reduced levels. Reuse the prepared pair path to avoid a
    // second round of simplification and preserve UV and joint seams.
    source.atlas_coarse.push(Some(low));
    Ok(i)
}
fn maps(source: &mut Source, mut data: Vec<Vec<u8>>, parts: &mut [[RawPiece; 2]]) -> Result<()> {
    let mut slots = BTreeMap::new();
    for pair in parts {
        for p in pair {
            for index in [&mut p.material.texture, &mut p.material.emissive_map, &mut p.material.relief_map, &mut p.material.layer_map, &mut p.material.stretched_map, &mut p.material.compressed_map]
                .into_iter()
                .flatten()
            {
                if let Some(&dst) = slots.get(index) {
                    *index = dst;
                    continue;
                }
                let src = data
                    .get_mut(*index as usize)
                    .context("unknown donor texture")?;
                let dst = source.texture(std::mem::take(src))?;
                slots.insert(*index, dst);
                *index = dst;
            }
        }
    }
    Ok(())
}

pub(super) fn build(root: &DiskPath, p: &Project, name: &str, a: &Value) -> Result<Plan> {
    let (body, mut profile, slots) = recipe(p, name, a)?;
    let mut inputs = Inputs::default();
    let asset = inputs.read(p, &body)?;
    let mut original = load(root, asset)?;
    let data = &mut original.imported;
    profile.validate(data.model.pieces.len())?;
    let mut rest = Pose::default();
    data.model
        .rig
        .sample(&data.stream.keys, None, 0., false, &mut rest);
    let mut skeleton = controls::append(data, &profile, &rest)?;
    // Rigid fit trials sample the just-created normalised socket frames.
    data.model
        .rig
        .sample(&data.stream.keys, None, 0., false, &mut rest);
    let measurements = anatomy::measure(data, &profile, &skeleton, &rest)?;
    let reference = Body {
        profile: &profile,
        imported: data,
        rest: &rest,
        skeleton: &skeleton,
        measurements: &measurements,
    };
    let mut attempts = vec![];
    let mut issues = vec![];
    let mut additions = BTreeMap::new();
    let mut hidden = BTreeSet::new();
    let mut budget = 128 * 1024 * 1024usize;
    let mut trials = fitting::Trials::default();
    let mut capacity=socket_clips::Capacity::new(data,&skeleton);
    for (slot, order) in slots {
        let mut log = vec![];
        let mut chosen = None;
        for part in order.options {
            id(&part.asset)?;
            let Some(donor) = p.assets.get(&part.asset) else {
                log.push(json!({"asset":part.asset,"reason":"missing_asset"}));
                continue;
            };
            budget = budget
                .checked_sub(donor.bytes)
                .context("assembly exceeds 128 MiB of attempted input reads")?;
            match reference.test(root, p, donor, &part, &capacity, &mut trials, &mut budget) {
                Ok(addition) => {
                    capacity.reserve(&addition.clips);
                    hidden.extend(addition.hide.iter().copied());
                    inputs.read(p, &part.asset)?;
                    if let Some(surface) = addition
                        .selected
                        .choice
                        .material
                        .as_ref()
                        .and_then(|m| m.surface.as_ref())
                    {
                        inputs.read(p, surface)?;
                    }
                    chosen = Some(part.asset);
                    additions.insert(slot.clone(), addition);
                    break;
                }
                Err(error) => log.push(json!({"asset":part.asset,"reason":format!("{error:#}")})),
            }
        }
        let row = json!({"slot":slot,"optional":order.optional,"selected":chosen,"rejected":log});
        if chosen.is_none() && !order.optional {
            issues.push(row.clone());
        }
        attempts.push(row);
    }
    let threshold = data
        .model
        .detail
        .as_ref()
        .map_or(112, |level| level.threshold as u32);
    let mut source = Source {
        basis: Some(correction(&data.model)),
        ..Default::default()
    };
    let mut body_pieces = vec![None; data.model.pieces.len()];
    let mut body_levels = Vec::new();
    let mut reader = PairReader::new(data);
    for (i, slot) in body_pieces.iter_mut().enumerate() {
        if !hidden.contains(&i) {
            *slot = Some(body_levels.len());
            body_levels.push(reader.read(i));
        }
    }
    ensure!(
        !body_levels.is_empty(),
        "cannot hide every piece of the reference body"
    );
    for (region, style) in &mut profile.materials {
        let visible = profile.regions[region]
            .iter()
            .filter_map(|&i| body_pieces[i])
            .collect::<BTreeSet<_>>();
        if visible.is_empty() {
            continue;
        }
        if let Some(name) = &style.surface {
            inputs.read(p, name)?;
        }
        let parts = body_levels
            .iter_mut()
            .enumerate()
            .filter_map(|(i, levels)| visible.contains(&i).then_some(levels))
            .flatten();
        style.apply(root, p, &mut original.maps, parts, &mut budget)?;
    }
    maps(&mut source, original.maps, &mut body_levels)?;
    for section in body_levels {
        append_pair(&mut source, section)?;
    }
    source.material_names.extend(
        original.report["materials"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned),
    );
    source.rig = std::mem::take(&mut data.model.rig);
    source.keys = std::mem::take(&mut data.stream.keys);
    let mut parts = BTreeMap::new();
    for (name, mut addition) in additions {
        // Give each socket-mounted costume or face its own target groups.
        // Mesh transforms were baked into binding-local vertices above,
        // so these children are identity matrices underneath the socket.
        if !addition.morphs.is_empty() {
            let parent = addition
                .selected
                .choice
                .socket
                .as_ref()
                .and_then(|s| skeleton.sockets.get(s))
                .context("missing socket for morph targets")?
                .node;
            let mut mapping = BTreeMap::new();
            let mut groups = vec![];
            for (src, targets) in addition.morphs {
                let label = format!("part.{name}.{src}");
                ensure!(
                    !source.rig.nodes.iter().any(|n| n.name == label),
                    "reserved part node {label} already exists"
                );
                let index = source.rig.nodes.len();
                ensure!(index < MAX_NODES, "socket part exceeds node budget");
                mapping.insert(src, index);
                groups
                    .push(json!({"source":src,"node":index,"name":label,"controls":targets.len()}));
                source.rig.nodes.push(Node {
                    name: label,
                    parent: Some(parent),
                    ..Node::default()
                });
                source.rig.morphs.insert(index, targets);
            }
            addition.selected.alignment["morphNodes"] = json!(groups);
            for p in addition
                .pieces
                .iter_mut()
                .flatten()
                .filter(|p| !p.targets.is_empty())
            {
                p.node = Some(mapping[&p.node.context("missing socket target")?]);
            }
            addition.clips.install(&mut source,&mut skeleton,&mapping)?;
        }
        maps(&mut source, addition.maps, &mut addition.pieces)?;
        for piece in addition.pieces {
            addition
                .selected
                .pieces
                .push(append_pair(&mut source, piece)?);
        }
        source.material_names.insert(name.clone());
        parts.insert(name, addition.selected);
    }
    controls::expressions(
        &mut source,
        &mut profile,
        &mut skeleton,
        a.get("profile").is_none(),
    )?;
    let coarse = source
        .atlas_coarse
        .iter()
        .flatten()
        .map(|p| p.indices.len() / 3)
        .sum::<usize>();
    ensure!(
        coarse <= 500000 && source.triangles <= 500000,
        "assembled character exceeds 500,000 triangles per level"
    );
    let recipe = json!({"threshold":threshold,"mergeStatic":false,"triangles":source.triangles,"coarseTriangles":coarse});
    let inherited = &asset.settings["motion"];
    let mut package = source.finish_indexed("character", &recipe, inherited)?;
    let mut metadata = json!({"importer":2});
    keep_timing(&mut package, &mut metadata, inherited, &recipe)?;
    let bytes = package.encode()?;
    let max_bytes = p.budgets().assets.max_file_bytes;
    if (bytes.len() as u64) > max_bytes {
        issues.push(json!({"code":"model_budget","bytes":bytes.len(),"limit":max_bytes}));
    }
    let character = Character {
        version: 1,
        digest: world::digest(&bytes),
        body,
        body_digest: asset.digest.clone(),
        profile,
        skeleton,
        measurements,
        parts,
        body_pieces,
    };
    ensure!(
        serde_json::to_vec(&character)?.len() <= MAX_METADATA,
        "character metadata exceeds {} MiB", MAX_METADATA / (1024 * 1024)
    );
    metadata["character"] = json!(character);
    Ok(Plan {
        package,
        character,
        metadata,
        inputs,
        attempts,
        issues,
    })
}
