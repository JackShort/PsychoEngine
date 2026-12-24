//! Fitted world-space skeletons become compact parent-first `Rig` records.
use super::*;
use crate::schema::{
    MAX_RIG_CHAINS, MAX_RIG_COLLIDERS, MAX_RIG_DIGITS, MAX_RIG_JOINTS, MAX_RIG_SPRINGS,
};
use std::f64::consts::PI;

pub fn schema() -> Value {
    json!({
        "source": "joints:[{name,parent?,position,orientation?,axis?,radius?,tip?}], chains:[{id,nodes:[root,hinge,end],kind,bend,tip?,tolerance?,flex?,swing?,stiffness?,optional?}]",
        "units": "Fitted positions in metres after scale. Orientation is world [x,y,z,w]. Angles in radians. Positive Y up. Parents by name, source index, -1 or null. Joint tips are optional end-site metadata. Chain tips determine solver offsets.",
        "limits": {
            "joints": MAX_RIG_JOINTS,
            "chains": MAX_RIG_CHAINS,
            "pairs": MAX_RIG_JOINTS / 2,
            "digits": MAX_RIG_DIGITS,
            "springs": MAX_RIG_SPRINGS,
            "colliders": MAX_RIG_COLLIDERS
        },
        "extras": "spine, scale, pairs, roles, optional role names, control, digits, springs, colliders, grips, sockets and morphs. See guide.",
        "chains": "Disjoint direct two-link point, support or palm chains. flex:[min,max] and swing restrict reach. Optional missing chains are reported.",
        "compile": "profile has solve indices, skipped roles, metadata and a checked Rig. entities[0].components.Rig is ready for a separate asset entity.",
        "probe": "effector is a chain ID. target is its actor-space tip in fitted metres. Defaults to its rest tip. An unreachable request is a valid solver test."
    })
}

fn visit(i: usize, parents: &[Option<usize>], marks: &mut [u8], order: &mut Vec<usize>) -> R<()> {
    if marks[i] == 2 {
        return Ok(());
    }
    need(marks[i] != 1, "joints.parent", "cyclic chain")?;
    marks[i] = 1;
    if let Some(p) = parents[i] {
        visit(p, parents, marks, order)?;
    }
    marks[i] = 2;
    order.push(i);
    Ok(())
}

fn point(values: [f64; 3], scale: f64, w: f64, path: &str) -> R<[f64; 4]> {
    let out = [values[0] * scale, values[1] * scale, values[2] * scale, w];
    need(
        out.iter().all(|x| x.abs() <= 10_000.0),
        path,
        "scaled coordinates exceed Rig range",
    )?;
    Ok(out)
}

fn direction(v: [f64; 3], path: &str) -> R<[f64; 3]> {
    need(norm(&v) > 1e-6, path, "expected a nonzero direction")?;
    Ok(v)
}

fn distance(a: [f64; 4], b: [f64; 4]) -> f64 {
    norm(&[a[0] - b[0], a[1] - b[1], a[2] - b[2]])
}

fn keymap<'a>(src: &'a Value, key: &str) -> R<&'a Obj> {
    let fields = obj(&src[key], key)?;
    need(fields.len() <= MAX_RIG_JOINTS, key, "exceeds maximum entries")?;
    for k in fields.keys() {
        name(&json!(k), key)?;
    }
    Ok(fields)
}

pub fn cook(v: &Value, label: &str, compile: bool, probe: Option<&Value>) -> Reply {
    keys(
        v,
        "rig",
        "id version kind joints scale spine chains control pairs roles optional digits grips sockets morphs springs colliders",
    )?;
    let scale = scalar(v, "scale", 1.0, 1e-8, 10_000.0)?;
    let control = vec_or(v, "control", [0.18, 0.31, 0.2, 0.84], 0.0, 10.0)?;
    let joints = array(&v["joints"], "joints", 1, MAX_RIG_JOINTS)?;
    let n = joints.len();
    let mut source = BTreeMap::new();
    for (i, j) in joints.iter().enumerate() {
        keys(
            j,
            &format!("joints[{i}]"),
            "name position parent axis orientation radius tip",
        )?;
        let k = name(&j["name"], "joints.name")?;
        need(
            source.insert(k, i).is_none(),
            "joints.name",
            "ambiguous name",
        )?;
    }
    let parents = joints
        .iter()
        .map(|j| {
            Ok(match &j["parent"] {
                Value::Null => None,
                Value::Number(t) if t.as_i64() == Some(-1) => None,
                Value::Number(_) => Some(uint(&j["parent"], "joints.parent", 0, n - 1)?),
                p => Some(
                    *source
                        .get(name(p, "joints.parent")?)
                        .ok_or("joints.parent: unknown joint")?,
                ),
            })
        })
        .collect::<R<Vec<_>>>()?;
    let mut order = Vec::new();
    let mut marks = vec![0; n];
    for i in 0..n {
        visit(i, &parents, &mut marks, &mut order)?;
    }
    let names = order
        .iter()
        .map(|i| joints[*i]["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    let lookup = |key: &Value, path: &str| -> R<usize> {
        let s = name(key, path)?;
        names
            .iter()
            .position(|x| *x == s)
            .ok_or_else(|| format!("{path}: missing joint {s}"))
    };
    let spine = if v["spine"].is_null() {
        0
    } else {
        lookup(&v["spine"], "spine")?
    };
    let mut skipped = Vec::new();
    let mut roles = BTreeMap::new();
    let optional = unique(rows(v, "optional", MAX_RIG_JOINTS)?, "optional")?;
    if v.get("roles").is_some() {
        for (k, node) in keymap(v, "roles")? {
            if optional.contains(&k.as_str()) && !source.contains_key(name(node, "roles")?) {
                skipped.push(k.as_str());
            } else {
                roles.insert(k, lookup(node, "roles")?);
            }
        }
    }
    let mut bind = vec![ZERO; n];
    let mut axis = bind.clone();
    let mut limits = bind.clone();
    let mut frame = vec![IDENTITY; n];
    let mut mirror = (0..n).collect::<Vec<usize>>();
    for (k, &index) in order.iter().enumerate() {
        let j = &joints[index];
        let path = format!("joints[{index}]");
        if let Some(site) = j.get("tip") {
            point(
                vecn(site, "joints.tip", -1e9, 1e9)?,
                scale,
                0.0,
                "joints.tip",
            )?;
        }
        let parent = parents[index].map_or(0, |p| order.iter().position(|q| *q == p).unwrap() + 1);
        bind[k] = point(
            vecn(&j["position"], &format!("{path}.position"), -1e9, 1e9)?,
            scale,
            parent as f64,
            &path,
        )?;
        axis[k] = point(
            direction(
                vec_or(j, "axis", [0.0, 1.0, 0.0], -10_000.0, 10_000.0)?,
                &path,
            )?,
            1.0,
            scalar(j, "radius", 0.025, 0.0, 1e9)? * scale,
            &path,
        )?;
        frame[k] = quat(j, "orientation")?;
        limits[k] = [0.0, 0.0, -1.0, 0.62];
    }
    for pair in rows(v, "pairs", MAX_RIG_JOINTS / 2)? {
        let nodes = array(pair, "pairs", 2, 2)?;
        let (a, b) = (lookup(&nodes[0], "pairs")?, lookup(&nodes[1], "pairs")?);
        need(
            a != b && mirror[a] == a && mirror[b] == b,
            "pairs",
            "ambiguous symmetry",
        )?;
        mirror.swap(a, b);
    }
    let mut occupied = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut effectors = BTreeMap::new();
    let mut bounds = BTreeMap::new();
    let mut chains = Vec::new();
    let mut poles = Vec::new();
    let mut tips = Vec::new();
    let mut plant = 0u32;
    for (i, q) in array(&v["chains"], "chains", 0, MAX_RIG_CHAINS)?
        .iter()
        .enumerate()
    {
        let path = format!("chains[{i}]");
        keys(
            q,
            &path,
            "id kind nodes optional bend tip tolerance flex swing stiffness",
        )?;
        let key = name(&q["id"], "chains.id")?;
        need(ids.insert(key), &path, "duplicate effector")?;
        let nodes = array(&q["nodes"], "chains.nodes", 3, 3)?;
        let refs = unique(nodes, "chains.nodes")?;
        let kind = match name(&q["kind"], "chains.kind")? {
            "point" => 0,
            "support" => 1,
            "palm" => 2,
            _ => return Err(format!("{path}.kind: expected point, support or palm")),
        };
        let bend = direction(
            vecn(&q["bend"], "chains.bend", -10_000.0, 10_000.0)?,
            "chains.bend",
        )?;
        let tip = point(
            vec_or(q, "tip", [0.0; 3], -1e9, 1e9)?,
            scale,
            scalar(q, "tolerance", 0.01, 0.0001, 10.0)?,
            "chains.tip",
        )?;
        let [low, high] = vec_or(q, "flex", [0.0, 2.91], 0.0, PI)?;
        need(low < high, &path, "flex requires low < high")?;
        let swing = scalar(q, "swing", PI, 0.0, PI)?;
        let stiffness = scalar(q, "stiffness", 0.62, 0.0, 1.0)?;
        if flag(q, "optional")? && refs.iter().any(|r| !source.contains_key(*r)) {
            skipped.push(key);
            continue;
        }
        let (a, b, c) = (
            lookup(&nodes[0], &path)?,
            lookup(&nodes[1], &path)?,
            lookup(&nodes[2], &path)?,
        );
        need(
            bind[b][3] as usize == a + 1 && bind[c][3] as usize == b + 1,
            &path,
            "requires direct parent links",
        )?;
        need(
            [a, b, c].into_iter().all(|j| occupied.insert(j)),
            &path,
            "ambiguous actuator ownership",
        )?;
        let (x, y) = (distance(bind[a], bind[b]), distance(bind[b], bind[c]));
        need(x.min(y) > 0.0005, &path, "degenerate segment")?;
        let reach = |angle: f64| (x * x + y * y + 2.0 * x * y * angle.cos()).max(0.0).sqrt();
        let (short, long) = (reach(high), reach(low));
        need(long <= 10_000.0, &path, "reach exceeds Rig range")?;
        limits[b][0] = short;
        limits[b][1] = long;
        limits[a][2] = swing.cos();
        limits[a][3] = stiffness;
        let slot = effectors.len();
        effectors.insert(key, slot);
        bounds.insert(key, [short, long]);
        if kind == 1 && slot < 32 {
            plant |= 1u32 << slot;
        }
        chains.push([a as f64, b as f64, c as f64, kind as f64]);
        tips.push(tip);
        poles.push(point(bend, 1.0, 0.0, &path)?);
    }
    let raw_digits = rows(v, "digits", MAX_RIG_DIGITS)?;
    let raw_springs = rows(v, "springs", MAX_RIG_SPRINGS)?;
    let raw_colliders = rows(v, "colliders", MAX_RIG_COLLIDERS)?;
    let mut digits = Vec::with_capacity(raw_digits.len());
    let mut springs = Vec::with_capacity(raw_springs.len());
    let mut colliders = Vec::with_capacity(raw_colliders.len());
    for d in raw_digits {
        keys(d, "digits", "joint hand finger axis curl")?;
        let j = lookup(&d["joint"], "digits.joint")?;
        let k = *effectors
            .get(name(&d["hand"], "digits.hand")?)
            .ok_or("digits.hand: unknown effector")?;
        let finger = uint(&d["finger"], "digits.finger", 0, 4)?;
        need(
            chains[k][3] == 2.0 && occupied.insert(j),
            "digits",
            "expected a free joint owned by a palm",
        )?;
        let mut at = bind[j][3] as usize;
        let palm = chains[k][2] as usize + 1;
        while at > 0 && at != palm {
            at = bind[at - 1][3] as usize;
        }
        need(
            at == palm,
            "digits.joint",
            "joint must descend from this palm",
        )?;
        axis[j][..3].copy_from_slice(&direction(
            vec_or(d, "axis", [1.0, 0.0, 0.0], -10_000.0, 10_000.0)?,
            "digits.axis",
        )?);
        digits.push([
            (j + 1) as f64,
            k as f64,
            finger as f64,
            scalar(d, "curl", 1.3, -PI, PI)?,
        ]);
    }
    for s in raw_springs {
        keys(s, "springs", "joint swing k damping gravity")?;
        let j = lookup(&s["joint"], "springs.joint")?;
        need(
            bind[j][3] > 0.0 && occupied.insert(j),
            "springs",
            "spring needs a free child",
        )?;
        limits[j][2] = scalar(s, "swing", 0.7, 0.0, PI)?.cos();
        springs.push([
            (j + 1) as f64,
            scalar(s, "k", 75.0, 0.0, 10_000.0)?,
            scalar(s, "damping", 7.0, 0.0, 10_000.0)?,
            scalar(s, "gravity", 0.33, -10_000.0, 10_000.0)?,
        ]);
    }
    for c in raw_colliders {
        keys(c, "colliders", "joint radius")?;
        let j = lookup(&c["joint"], "colliders.joint")?;
        colliders.push([
            (j + 1) as f64,
            num(&c["radius"], "colliders.radius", 1e-8, 10_000.0 / scale)? * scale,
            0.0,
            0.0,
        ]);
    }
    for key in ["grips", "sockets", "morphs"] {
        if v.get(key).is_none() {
            continue;
        }
        for (k, item) in keymap(v, key)? {
            match key {
                "grips" => {
                    vecn::<5>(item, k, 0.0, 1.0)?;
                }
                "sockets" => {
                    keys(item, k, "node offset orientation")?;
                    lookup(&item["node"], k)?;
                    vec_or(item, "offset", [0.0; 3], -10_000.0, 10_000.0)?;
                    quat(item, "orientation")?;
                }
                _ => {
                    name(item, k)?;
                }
            }
        }
    }
    let mut report = json!({
        "jointCount": n,
        "order": names,
        "roles": roles,
        "effectors": effectors,
        "reachMetres": bounds,
        "plantMask": plant,
        "skipped": skipped,
        "scale": scale,
        "digits": digits.len(),
        "springs": springs.len(),
        "colliders": colliders.len()
    });
    let mut out = Vec::new();
    if compile || probe.is_some() {
        let count = effectors.len();
        let rig = json!({
            "version": 1,
            "joints": n,
            "count": count,
            "spine": spine,
            "bind": bind,
            "axis": axis,
            "frame": frame,
            "mirror": mirror,
            "limits": limits,
            "chains": chains,
            "tips": tips,
            "poles": poles,
            "digits": digits,
            "springs": springs,
            "colliders": colliders,
            "control": control
        });
        let item = json!({"id": label, "components": {"Rig": rig}});
        if compile {
            let mut profile = json!({
                "name": label,
                "version": 1,
                "units": ["metre", "radian", "second"],
                "scale": scale,
                "joints": names,
                "effectors": effectors,
                "roles": roles,
                "skipped": skipped,
                "rig": rig
            });
            for k in ["grips", "sockets", "morphs"] {
                profile[k] = v.get(k).cloned().unwrap_or_else(|| json!({}));
            }
            profile["digest"] = json!(hash(&profile));
            out.push(product("profile", &profile));
            out.push(product("entities", &json!([item])));
        }
        if let Some(args) = probe {
            keys(args, "args", "source effector target")?;
            let actor = actor(label);
            let entities = json!([
                item,
                {"id": actor, "components": {"Posture": {"rig": label, "plantMask": 0}}}
            ]);
            let calls = if count > 0 {
                let slot = if let Some(x) = args.get("effector") {
                    *effectors
                        .get(name(x, "effector")?)
                        .ok_or("effector: unknown active chain")?
                } else {
                    0
                };
                let end = bind[chains[slot][2] as usize];
                let tip = tips[slot];
                let target = vec_or(
                    args,
                    "target",
                    [end[0] + tip[0], end[1] + tip[1], end[2] + tip[2]],
                    -100_000.0,
                    100_000.0,
                )?;
                report["slot"] = json!(slot);
                json!([
                    {
                        "tick": 1,
                        "method": "reach",
                        "args": {
                            "actor": actor,
                            "slot": slot,
                            "id": 1,
                            "space": 1,
                            "point": target,
                            "orientation": IDENTITY,
                            "weight": 1,
                            "tolerance": tip[3],
                            "fadeTicks": 2
                        }
                    },
                    {"tick": 6, "method": "constraint", "args": {"actor": actor, "slot": slot}}
                ])
            } else {
                need(
                    args.get("effector").is_none() && args.get("target").is_none(),
                    "probe",
                    "no active chains",
                )?;
                json!([{"tick": 6, "method": "joint", "args": {"actor": actor, "index": spine}}])
            };
            out.push(product("case", &standard_case(entities, 6, calls)));
        }
    }
    Ok((report, out))
}
