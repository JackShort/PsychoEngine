//! Resolve named anatomy conservatively. Keep original node indices stable
//! and add ordinary constant children for attachments. Named expressions
//! become additive, one-second weight clips without re-keying body motion.
use super::*;
use world::visual::{MORPH_LIMIT, MorphControl};

pub(super) fn anatomical(name: &str) -> Option<String> {
    let normalized = retarget::canonical(name);
    match normalized.as_str() {
        "pelvis" | "spine" | "chest" | "neck" | "head" | "jaw" | "tail" => return Some(normalized),
        "neck1" => return Some("neck".into()),
        _ => {}
    }
    let (stem, side) = if let Some(s) = normalized.strip_suffix('l') {
        (s, "L")
    } else if let Some(s) = normalized.strip_suffix('r') {
        (s, "R")
    } else {
        return None;
    };
    let stem = match stem {
        "upperarm" => "upperArm",
        "lowerarm" => "lowerArm",
        "knee" => "calf",
        "ball" => "toe",
        "clavicle" | "hand" | "thigh" | "calf" | "foot" | "toe" | "eye" => stem,
        _ => return None,
    };
    Some(format!("{stem}.{side}"))
}
pub(super) fn discover(rig: &Rig) -> (BTreeMap<String, usize>, Vec<String>) {
    let mut hits = BTreeMap::<String, Vec<usize>>::new();
    for (i, n) in rig.nodes.iter().enumerate() {
        if let Some(s) = anatomical(&n.name) {
            hits.entry(s).or_default().push(i);
        }
    }
    let mut roles = BTreeMap::new();
    let mut ambiguous = vec![];
    for (name, nodes) in hits {
        if nodes.len() == 1 {
            roles.insert(name, nodes[0]);
        } else {
            ambiguous.push(name);
        }
    }
    (roles, ambiguous)
}

fn mount(
    rig: &mut Rig,
    world: Mat4,
    name: &str,
    parent: usize,
    opt: Option<&SocketSpec>,
) -> Result<Mount> {
    let label = format!("socket.{name}");
    ensure!(
        !rig.nodes.iter().any(|n| n.name == label),
        "reserved socket node {label} already exists"
    );
    let offset = Vec3::from_array(opt.map_or([0.; 3], |v| v.offset));
    ensure!(offset.abs().max_element() <= 1000., "invalid socket offset");
    let rotation = rotation(opt.map_or(identity(), |v| v.rotation))?;
    let accepts = opt.map_or_else(Vec::new, |v| v.accepts.clone());
    ensure!(accepts.len() <= 256, "at most 256 item types per socket");
    check_ids(accepts.iter())?;
    // Fitted bones may still carry centimetre-to-metre or exporter scales.
    // Remove them at bind, preserving handedness, then follow all changes
    // to the animated frame (including authored scale channels).
    let axis = |x: Vec3| x.try_normalize().context("singular socket frame");
    let x = axis(world.x_axis.truncate())?;
    let z = axis(x.cross(world.y_axis.truncate()))?;
    let y = z.cross(x);
    ensure!(
        world.determinant().abs() > 1e-25,
        "non-invertible socket frame"
    );
    let z = z * world.determinant().signum();
    let frame = Mat4::from_cols(x.extend(0.), y.extend(0.), z.extend(0.), world.w_axis);
    let local = world.inverse() * frame * Mat4::from_rotation_translation(rotation, offset);
    ensure!(local.is_finite(), "invalid local socket frame");
    let node = rig.nodes.len();
    rig.nodes.push(Node {
        name: label,
        parent: Some(parent),
        matrix: Some(local.to_cols_array()),
        ..Node::default()
    });
    Ok(Mount {
        node,
        parent,
        accepts,
    })
}

fn inferred_expression(raw: &str) -> Option<&'static str> {
    let key = raw
        .rsplit([':', '|'])
        .next()?
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect::<String>();
    Some(match key.as_str() {
        "smile" | "smileleft" | "smileright" | "smilel" | "smiler" | "mouthsmile"
        | "mouthsmileleft" | "mouthsmileright" | "mouthsmilel" | "mouthsmiler" => "smile",
        "blink" | "blinkleft" | "blinkright" | "blinkl" | "blinkr" | "eyeblinkleft"
        | "eyeblinkright" | "eyeblinkl" | "eyeblinkr" => "blink",
        "jawopen" | "mouthopen" => "jawOpen",
        "mouthfrown" | "mouthfrownleft" | "mouthfrownright" | "mouthfrownl" | "mouthfrownr"
        | "frown" => "frown",
        "browinnerup" | "browraise" => "browRaise",
        _ => return None,
    })
}

pub(super) fn expressions(
    source: &mut Source,
    profile: &mut Profile,
    skeleton: &mut Skeleton,
    inherited: bool,
) -> Result<()> {
    let visible = source
        .pieces
        .iter()
        .filter(|p| !p.targets.is_empty())
        .filter_map(|p| p.node)
        .collect::<BTreeSet<_>>();
    let rig = &mut source.rig;
    let keys = &mut source.keys;
    let mut all = BTreeMap::<String, Vec<MorphControl>>::new();
    for (&node, targets) in &rig.morphs {
        if !visible.contains(&node) {
            continue;
        }
        for (i, t) in targets.iter().enumerate() {
            if (t.weight - 1.).abs() < 1e-7 {
                continue;
            }
            if let Some(name) = inferred_expression(&t.name) {
                all.entry(name.into()).or_default().push(MorphControl {
                    node: format!("#{node}"),
                    target: format!("#{i}"),
                    weight: 1.,
                    mix: 1.,
                });
            }
        }
    }
    // Face nodes move when earlier slots are removed. Preserve their
    // stable names in a stored profile, even if selected by #index.
    // Removing a module suspends its named controls until reattachment.
    for (name, controls) in &mut profile.expressions {
        let mut missing = None;
        for control in controls.iter_mut() {
            let mapped = rig
                .node_index(&control.node)
                .filter(|n| visible.contains(n))
                .and_then(|n| rig.morph_index(n, &control.target).map(|t| (n, t)));
            let Some((n, t)) = mapped else {
                missing = Some(format!(
                    "missing visible target {} on {}",
                    control.target, control.node
                ));
                break;
            };
            if n >= skeleton.nodes + skeleton.sockets.len() {
                control.node = rig.nodes[n].name.clone();
                let label = &rig.morphs[&n][t].name;
                if !label.starts_with('#') {
                    control.target = label.clone();
                }
            }
        }
        if let Some(reason) = missing {
            ensure!(inherited, "expression {name} has {reason}");
            all.remove(name);
            skeleton.inactive_expressions.insert(name.clone(), reason);
            continue;
        }
        all.insert(name.clone(), controls.clone());
    }
    ensure!(
        all.len() <= MAX_EXPRESSIONS && rig.clips.len() + all.len() <= MAX_CLIPS,
        "character exceeds expression or clip budget"
    );
    for (name, controls) in all {
        ensure!(
            (1..=world::visual::MAX_MORPH_CONTROLS).contains(&controls.len()),
            "expression {name} needs 1..{} morph controls",
            world::visual::MAX_MORPH_CONTROLS
        );
        let mut groups = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut changed = false;
        for c in controls {
            let n = rig
                .node_index(&c.node)
                .with_context(|| format!("unknown or ambiguous expression node {}", c.node))?;
            let t = rig
                .morph_index(n, &c.target)
                .with_context(|| format!("unknown target {} on {}", c.target, c.node))?;
            ensure!(
                seen.insert((n, t)),
                "duplicate target {} in {name}",
                c.target
            );
            ensure!(
                c.weight.abs() <= MORPH_LIMIT && (0.0..=1.).contains(&c.mix),
                "invalid expression weight or mix"
            );
            let first = t / 4 * 4;
            let row = groups.entry((n, first)).or_insert_with(|| {
                let mut values = [0.; 4];
                for (dst, label) in values.iter_mut().zip(&rig.morphs[&n][first..]) {
                    *dst = label.weight;
                }
                values
            });
            let delta = (c.weight - row[t - first]) * c.mix;
            row[t - first] += delta;
            changed |= delta.abs() >= 1e-7;
        }
        if !changed {
            ensure!(inherited, "expression {name} leaves all targets at rest");
            skeleton
                .inactive_expressions
                .insert(name, "all targets already at rest weights".into());
            continue;
        }
        let label = format!("expression.{name}");
        ensure!(
            rig.clip_index(&label).is_none(),
            "reserved expression clip {label} already exists"
        );
        ensure!(
            keys.len() + groups.len() <= NATIVE_MAX_KEYS,
            "expression key budget exceeded"
        );
        let mut channels = vec![];
        for ((node, first), value) in groups {
            channels.push(Channel {
                node,
                path: Path::Weights(first as u16),
                curve: Curve::Step,
                first: keys.len() as u32,
                count: 1,
            });
            keys.push(Key { time: 0., value });
        }
        rig.clips.push(Clip {
            name: label.clone(),
            length: 1.,
            channels,
        });
        skeleton.expressions.insert(name, label);
    }
    Ok(())
}

pub(super) fn append(data: &mut Imported, profile: &Profile, rest: &Pose) -> Result<Skeleton> {
    let xf = correction(&data.model);
    let rig = &mut data.model.rig;
    let nodes = rig.nodes.len();
    ensure!(
        nodes > 0,
        "character needs an articulated reference skeleton. Use models.prepare with settings.rig first"
    );
    let reference = world::fingerprint(&(&rig.nodes, &rig.skins, xf.to_cols_array()));
    let (mut roles, mut ambiguous) = discover(rig);
    for (role, key) in &profile.roles {
        let i = rig
            .node_index(key)
            .with_context(|| format!("unknown or ambiguous role node {key}"))?;
        roles.insert(role.clone(), i);
        ambiguous.retain(|v| v != role);
    }
    let mut bindings = roles.clone();
    for (name, spec) in &profile.sockets {
        let i = match (&spec.node, &spec.role) {
            (Some(key), None) => rig
                .node_index(key)
                .with_context(|| format!("unknown or ambiguous socket node {key}"))?,
            (None, Some(role)) => *roles
                .get(role)
                .with_context(|| format!("unresolved socket role {role}"))?,
            _ => bail!("socket {name} needs exactly one of node or role"),
        };
        bindings.insert(name.clone(), i);
    }
    ensure!(
        bindings.len() <= MAX_SOCKETS && bindings.len() + nodes <= MAX_NODES,
        "socket count exceeds character node budget"
    );
    let mut sockets = BTreeMap::new();
    for (name, parent) in bindings {
        let socket = mount(
            rig,
            xf * rest.world[parent],
            &name,
            parent,
            profile.sockets.get(&name),
        )
        .with_context(|| format!("invalid socket {name}"))?;
        sockets.insert(name, socket);
    }
    let mut actions = BTreeMap::new();
    for c in &rig.clips {
        actions.insert(c.name.clone(), c.name.clone());
    }
    for (action, clip) in &profile.actions {
        ensure!(
            rig.clip_index(clip).is_some(),
            "action {action} requires unknown clip {clip}"
        );
        actions.insert(action.clone(), clip.clone());
    }
    rig.validate(&data.stream.keys)
        .map_err(anyhow::Error::msg)?;
    Ok(Skeleton {
        reference,
        nodes,
        roles,
        ambiguous,
        sockets,
        expressions: BTreeMap::new(),
        inactive_expressions: BTreeMap::new(),
        actions,
    })
}

/// Resolve semantic aliases into the same public presentation state used by
/// Psychoscript. Multiple expressions add deltas from rest in sorted order.
pub(super) fn preview(a: &Value, kit: &Skeleton) -> Result<Value> {
    let mut args = a.clone();
    if let Some(alias) = a.opt("action") {
        ensure!(a.get("clip").is_none(), "choose action or clip");
        args["clip"] = json!(
            kit.actions
                .get(alias)
                .with_context(|| format!("unknown action {alias}"))?
        );
    }
    if let Some(request) = a.get("expressions") {
        let strengths: BTreeMap<String, f32> = serde_json::from_value(request.clone())?;
        let mut layers = match args["animation"].get("layers") {
            Some(v) => v
                .as_array()
                .context("animation.layers must be an array")?
                .clone(),
            None => vec![],
        };
        for (name, weight) in strengths {
            let clip = kit
                .expressions
                .get(&name)
                .with_context(|| format!("unknown expression {name}"))?;
            ensure!(
                (0.0..=1.).contains(&weight),
                "expression strength must be in 0..1"
            );
            layers.push(json!({"clip":clip,"speed":0.0,"additive":true,"weight":weight}));
        }
        args["animation"]["layers"] = json!(layers);
    }
    Ok(args)
}
