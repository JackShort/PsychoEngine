//! One skeleton from several files. The face and body meshes of a MetaHuman
//! are separate skeletal meshes that repeat the spine, neck and head joints.
//! The face adds several hundred joints that only Epic's rig logic moves.
use super::*;

fn worlds(rig: &Rig) -> Vec<Mat4> {
    let mut out = Vec::<Mat4>::with_capacity(rig.nodes.len());
    for node in &rig.nodes {
        let m = node
            .matrix
            .as_ref()
            .map_or_else(|| node.rest.matrix(), Mat4::from_cols_array);
        out.push(node.parent.map_or(m, |p| out[p] * m));
    }
    out
}

/// Rewrite every node reference after nodes were merged or removed. `map`
/// gives each old index its new one. Kept nodes stay in parent-first order.
fn renumber(source: &mut Source, map: &[Option<usize>]) -> Result<()> {
    let at = |i: usize| map[i].context("a removed node is still referenced");
    let nodes = std::mem::take(&mut source.rig.nodes);
    let mut kept = Vec::<Node>::new();
    for (i, mut node) in nodes.into_iter().enumerate() {
        if map[i] != Some(kept.len()) {
            continue;
        }
        node.parent = node.parent.map(at).transpose()?;
        ensure!(
            node.parent.is_none_or(|p| p < kept.len()),
            "merged skeleton lost its parent-first order"
        );
        kept.push(node);
    }
    source.rig.nodes = kept;
    for skin in &mut source.rig.skins {
        for j in &mut skin.joints {
            *j = at(*j)?;
        }
    }
    for p in &mut source.pieces {
        p.node = p.node.map(at).transpose()?;
    }
    let mut morphs = MorphGroups::new();
    for (node, targets) in std::mem::take(&mut source.rig.morphs) {
        ensure!(
            morphs.insert(at(node)?, targets).is_none(),
            "two shape lists share a merged node"
        );
    }
    source.rig.morphs = morphs;
    for clip in &mut source.rig.clips {
        for c in &mut clip.channels {
            c.node = at(c.node)?;
        }
        let mut seen = BTreeSet::new();
        clip.channels.retain(|c| seen.insert((c.node, c.path)));
    }
    Ok(())
}

/// Fold the nodes from `first` on into earlier nodes of the same name and
/// rest position. Returns merged names and joints that share a name but sit
/// elsewhere, which stay separate.
pub(super) fn merge(source: &mut Source, first: usize, extent: f32) -> Result<(Vec<String>, Vec<String>)> {
    let world = worlds(&source.rig);
    let rig = &source.rig;
    let mut names = BTreeMap::<&str, Vec<usize>>::new();
    for (i, n) in rig.nodes[..first].iter().enumerate() {
        names.entry(n.name.as_str()).or_default().push(i);
    }
    let tolerance = extent.max(1e-6) * 2e-3;
    let mut target = (0..rig.nodes.len()).collect::<Vec<_>>();
    let mut merged = vec![];
    let mut apart = vec![];
    for i in first..rig.nodes.len() {
        let node = &rig.nodes[i];
        let Some(&[to]) = names.get(node.name.as_str()).map(Vec::as_slice) else {
            continue;
        };
        let same_parent = match (node.parent, rig.nodes[to].parent) {
            (None, None) => true,
            (Some(a), Some(b)) => target[a] == b,
            _ => false,
        };
        let near = world[i].w_axis.distance(world[to].w_axis) <= tolerance
            && (0..3).all(|k| {
                let (a, b) = (world[i].col(k).truncate(), world[to].col(k).truncate());
                a.distance(b) <= 0.02 * a.length().max(b.length()).max(1e-12)
            });
        // An unnamed scene root carries only the unit and axis conversion.
        if near && (!node.name.is_empty() || same_parent) {
            target[i] = to;
            if !node.name.is_empty() {
                merged.push(node.name.clone());
            }
        } else if !node.name.is_empty() && source.rig.skins.iter().any(|s| s.joints.contains(&i)) {
            apart.push(node.name.clone());
        }
    }
    let mut map = vec![None; rig.nodes.len()];
    let mut next = 0;
    for i in 0..rig.nodes.len() {
        if target[i] == i {
            map[i] = Some(next);
            next += 1;
        }
    }
    for i in 0..map.len() {
        if target[i] != i {
            map[i] = map[target[i]];
        }
    }
    // A merge always points at an earlier node, so parents stay first.
    renumber(source, &map)?;
    merged.sort();
    apart.sort();
    Ok((merged, apart))
}

pub(super) struct Collapse {
    pub facial: usize,
    pub kept: Vec<String>,
    pub removed: usize,
    pub rebound: usize,
    /// Map from folded facial joint name to the surviving ancestor joint name it folded into.
    pub folded_to: BTreeMap<String, String>,
}

/// Bind every face vertex to the joints the engine can drive. A joint that
/// never moves relative to its parent deforms exactly like that parent, so
/// folding its weights upward changes nothing at rest or under body motion.
pub(super) fn collapse(source: &mut Source, keep: &BTreeSet<String>) -> Result<Collapse> {
    let rig = &source.rig;
    let animated = rig
        .clips
        .iter()
        .flat_map(|c| c.channels.iter())
        .filter(|c| !matches!(c.path, Path::Weights(_)))
        .map(|c| c.node)
        .collect::<BTreeSet<_>>();
    let facial = (0..rig.nodes.len())
        .map(|i| names::facial(&rig.nodes[i].name))
        .collect::<Vec<_>>();
    let folds = |i: usize| facial[i] && !animated.contains(&i) && !keep.contains(&rig.nodes[i].name);
    let mut target = vec![0; rig.nodes.len()];
    for i in 0..rig.nodes.len() {
        target[i] = match rig.nodes[i].parent {
            Some(p) if folds(i) => target[p],
            _ => i,
        };
    }
    let local = |i: usize| {
        rig.nodes[i]
            .matrix
            .as_ref()
            .map_or_else(|| rig.nodes[i].rest.matrix(), Mat4::from_cols_array)
    };
    let mut folded_to = BTreeMap::new();
    for i in 0..rig.nodes.len() {
        if target[i] != i {
            folded_to.insert(rig.nodes[i].name.clone(), rig.nodes[target[i]].name.clone());
        }
    }
    let mut out = Collapse {
        facial: facial.iter().filter(|f| **f).count(),
        kept: vec![],
        removed: 0,
        rebound: 0,
        folded_to,
    };
    let mut skins = vec![];
    let mut remaps = vec![];
    for skin in &rig.skins {
        let mut joints = Vec::<usize>::new();
        let mut inverse = Vec::<[f32; 16]>::new();
        let mut slots = vec![0u16; skin.joints.len()];
        // Joints that stay keep their own bind matrix and come first.
        for (slot, &node) in skin.joints.iter().enumerate() {
            if target[node] == node && !joints.contains(&node) {
                joints.push(node);
                inverse.push(skin.inverse[slot]);
            }
        }
        for (slot, &node) in skin.joints.iter().enumerate() {
            let to = target[node];
            let at = match joints.iter().position(|&j| j == to) {
                Some(at) => at,
                None => {
                    // The parent's bind matrix follows from the child's and
                    // the rest transforms between them.
                    let mut chain = Mat4::IDENTITY;
                    let mut up = node;
                    while up != to {
                        chain = local(up) * chain;
                        up = rig.nodes[up].parent.context("folded joint has no parent")?;
                    }
                    joints.push(to);
                    inverse.push((chain * Mat4::from_cols_array(&skin.inverse[slot])).to_cols_array());
                    joints.len() - 1
                }
            };
            slots[slot] = at as u16;
        }
        remaps.push(slots);
        skins.push(Skin { joints, inverse });
    }
    for p in &mut source.pieces {
        let Some(skin) = p.skin else { continue };
        let slots = &remaps[skin];
        if slots.iter().enumerate().all(|(i, &s)| i == s as usize) {
            continue;
        }
        for v in &mut p.vertices {
            let before = (v.joints, v.weights);
            let mut rows = Vec::<(u16, u16)>::with_capacity(4);
            for (j, w) in v.joints.into_iter().zip(v.weights) {
                if w == 0 {
                    continue;
                }
                let to = slots[j as usize];
                match rows.iter_mut().find(|r| r.0 == to) {
                    Some(row) => row.1 += w as u16,
                    None => rows.push((to, w as u16)),
                }
            }
            rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            v.joints = [0; 4];
            v.weights = [0; 4];
            for (k, (j, w)) in rows.into_iter().enumerate() {
                v.joints[k] = j;
                v.weights[k] = w as u8;
            }
            if v.weights == [0; 4] {
                v.weights[0] = 255;
            }
            out.rebound += (before != (v.joints, v.weights)) as usize;
        }
    }
    source.rig.skins = skins;
    // Drop face joints nothing refers to any more, leaves first.
    let rig = &source.rig;
    let mut used = vec![false; rig.nodes.len()];
    for skin in &rig.skins {
        for &j in &skin.joints {
            used[j] = true;
        }
    }
    for p in &source.pieces {
        if let Some(n) = p.node {
            used[n] = true;
        }
    }
    for &n in rig.morphs.keys().chain(&animated) {
        used[n] = true;
    }
    for i in 0..rig.nodes.len() {
        used[i] |= !facial[i] || keep.contains(&rig.nodes[i].name);
    }
    for i in (0..rig.nodes.len()).rev() {
        if used[i] {
            if let Some(p) = rig.nodes[i].parent {
                used[p] = true;
            }
        }
    }
    let mut map = vec![None; rig.nodes.len()];
    let mut next = 0;
    for i in 0..rig.nodes.len() {
        if used[i] {
            map[i] = Some(next);
            next += 1;
            if facial[i] {
                out.kept.push(rig.nodes[i].name.clone());
            }
        }
    }
    out.removed = rig.nodes.len() - next;
    renumber(source, &map)?;
    Ok(out)
}

/// Remove mesh and group nodes of levels that were not imported.
pub(super) fn prune(source: &mut Source, joints: &BTreeSet<String>) -> Result<usize> {
    let rig = &source.rig;
    let mut used = vec![false; rig.nodes.len()];
    for skin in &rig.skins {
        for &j in &skin.joints {
            used[j] = true;
        }
    }
    for p in &source.pieces {
        if let Some(n) = p.node {
            used[n] = true;
        }
    }
    for &n in rig.morphs.keys() {
        used[n] = true;
    }
    for c in rig.clips.iter().flat_map(|c| c.channels.iter()) {
        used[c.node] = true;
    }
    for i in 0..rig.nodes.len() {
        used[i] |= joints.contains(&rig.nodes[i].name);
    }
    for i in (0..rig.nodes.len()).rev() {
        if used[i] {
            if let Some(p) = rig.nodes[i].parent {
                used[p] = true;
            }
        }
    }
    let mut map = vec![None; rig.nodes.len()];
    let mut next = 0;
    for i in 0..rig.nodes.len() {
        if used[i] {
            map[i] = Some(next);
            next += 1;
        }
    }
    let removed = rig.nodes.len() - next;
    if removed > 0 {
        renumber(source, &map)?;
    }
    Ok(removed)
}
