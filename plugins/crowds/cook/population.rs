//! Resolve spawn bindings and slot positions before any project mutation.
use super::*;
type Foot = (V, f64);
fn gap((a, ra): Foot, (b, rb): Foot) -> f64 {
    let d = delta(a, b);
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() - ra - rb
}
fn check_camera(c: &Value, p: &str) -> R<()> {
    let eye = vec3(&c["eye"], &format!("{p}/eye"))?;
    let target = vec3(&c["target"], &format!("{p}/target"))?;
    if !nonzero(delta(eye, target)) {
        return Err(format!("{p} needs distinct eye and target"));
    }
    if let Some(f) = c.get("fov") {
        number(f, &format!("{p}/fov"), 1., 179.)?;
    }
    Ok(())
}
fn scalar_value(doc: &Value, k: &str, fallback: f64, min: f64, max: f64, path: &str) -> R<f64> {
    if let Some(x) = doc.get(k) {
        number(x, &format!("{path}/{k}"), min, max)
    } else {
        Ok(fallback)
    }
}
fn local(origin: V, forward: [f64; 2], offset: V) -> V {
    let [x, y, z] = offset;
    let [a, b] = forward;
    [
        origin[0] + b * x + a * z,
        origin[1] + y,
        origin[2] - a * x + b * z,
    ]
}
fn arg(group: u32, v: &Value, p: &str) -> R<Value> {
    let mut obj = object(v, p)?.clone();
    if obj.contains_key("group") {
        return Err(format!("{p}/group is assigned from group order"));
    }
    obj.insert("group".into(), json!(group));
    Ok(Value::Object(obj))
}
pub(super) fn plan(c: &Value, d: &Value) -> R<Value> {
    fields(
        d,
        "source",
        &[
            "scene",
            "title",
            "description",
            "ticks",
            "seed",
            "captures",
            "view",
            "angles",
            "terrain",
            "groups",
            "prepare",
            "events",
            "logical",
            "ambient",
            "counter",
        ],
    )?;
    if let Some(q) = d.get("view") {
        check_camera(q, "view")?;
    }
    for (i, q) in array(d, "angles", 128)?.iter().enumerate() {
        check_camera(q, &format!("angles/{i}"))?;
    }
    if let Some(v) = d.get("ticks") {
        integer(v, "ticks", 1, u32::MAX)?;
    }
    if let Some(v) = d.get("seed") {
        integer(v, "seed", 0, u32::MAX)?;
    }
    if let Some(v) = d.get("title") {
        text(v, "title")?;
    }
    if let Some(v) = d.get("scene") {
        id(v, "scene")?;
    }
    for x in array(d, "captures", 1024)? {
        integer(x, "captures", 0, u32::MAX)?;
    }
    let mut schedule = Schedule::default();
    schedule.extra(c, d, "prepare")?;
    let mut groups = Obj::new();
    let mut names = Obj::new();
    let mut bindings = Obj::new();
    let mut actors = Vec::new();
    let mut slots = Vec::new();
    let mut spawn: Vec<Foot> = Vec::new();
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    let mut distance = f64::INFINITY;
    let mut links = BTreeMap::new();
    let mut counts = 0;
    let mut custom = 0;
    let definitions = array(d, "groups", 16)?;
    for (n, p) in definitions.iter().enumerate() {
        let group = (n + 1) as u32;
        let path = format!("groups/{n}");
        fields(
            p,
            &path,
            &[
                "name",
                "count",
                "members",
                "formation",
                "from",
                "to",
                "start",
                "field",
                "profile",
                "gate",
                "offsets",
                "steering",
                "radius",
                "halfHeight",
                "controller",
                "mass",
            ],
        )?;
        let name = id(&p["name"], &format!("{path}/name"))?;
        if groups.insert(name.into(), json!(group)).is_some() {
            return Err(format!("{path}/name repeats group {name}"));
        }
        let members = array(p, "members", 256)?;
        let count = if let Some(v) = p.get("count") {
            integer(v, &format!("{path}/count"), 0, 256)? as usize
        } else {
            members.len()
        };
        if members.len() > count {
            return Err(format!("{path}/members has more entries than count"));
        }
        if actors.len() + count > 256 {
            return Err(format!("{path}/count exceeds 256 members across groups"));
        }
        let controller = match p.get("controller") {
            None | Some(Value::Bool(false)) => false,
            Some(Value::Bool(true)) => true,
            Some(x) if x == "project" => true,
            _ => return Err(format!("{path}/controller needs a boolean or project")),
        };
        if controller {
            counts += count;
        }
        let mass = scalar_value(p, "mass", 70., 0.001, 1e6, &path)?;
        let radius = scalar_value(p, "radius", 0.27, 0.01, 100., &path)?;
        let half = scalar_value(p, "halfHeight", 0., 0., 100., &path)?;
        let formation = &p["formation"];
        let columns = if let Some(v) = formation.get("columns") {
            integer(v, &format!("{path}/formation/columns"), 1, 256)? as usize
        } else {
            1
        };
        let [dx, dz] = if let Some(v) = formation.get("spacing") {
            vector(v, &format!("{path}/formation/spacing"), 0.001, 100000.)?
        } else {
            [1.2, 1.5]
        };
        let [fx, fz] = if let Some(v) = formation.get("facing") {
            vector(v, &format!("{path}/formation/facing"), -100000., 100000.)?
        } else {
            [0., 1.]
        };
        let norm = (fx * fx + fz * fz).sqrt();
        if norm < 1e-4 {
            return Err(format!("{path}/formation/facing needs a nonzero direction"));
        }
        let forward = [fx / norm, fz / norm];
        let profile = p
            .get("profile")
            .map(|v| arg(group, v, &format!("{path}/profile")))
            .transpose()?
            .unwrap_or_else(|| json!({"group":group}));
        schedule.push(c, 1, "configure", profile, &format!("{path}/profile"), true)?;
        if let Some(v) = p.get("gate") {
            schedule.push(
                c,
                1,
                "gate",
                arg(group, v, &path)?,
                &format!("{path}/gate"),
                true,
            )?;
        }
        let offsets = array(p, "offsets", 256)?;
        custom += offsets.len();
        if custom > 256 {
            return Err(format!("{path}/offsets exceeds the shared 256-slot table"));
        }
        if !offsets.is_empty() && offsets.len() < count {
            return Err(format!("{path}/offsets leaves unassigned slots"));
        }
        for (i, batch) in offsets.chunks(16).enumerate() {
            let mut rows = batch.to_vec();
            rows.resize(16, json!([0, 0, 0]));
            schedule.push(
                c,
                1,
                "offsets",
                json!({"group":group,"first":1+i*16,"count":batch.len(),"points":rows}),
                &format!("{path}/offsets"),
                true,
            )?;
        }
        for k in ["formation", "steering"] {
            if let Some(v) = p.get(k) {
                schedule.push(c, 1, k, arg(group, v, &path)?, &format!("{path}/{k}"), true)?;
            }
        }
        let goal = p
            .get("to")
            .map(|v| vec3(v, &format!("{path}/to")))
            .transpose()?;
        let origin = p
            .get("from")
            .map(|v| vec3(v, &format!("{path}/from")))
            .transpose()?;
        let start = if let Some(x) = p.get("start") {
            integer(x, &format!("{path}/start"), 1, u32::MAX)?
        } else {
            1
        };
        let field = if let Some(x) = p.get("field") {
            integer(x, &format!("{path}/field"), 0, 8)?
        } else {
            0
        };
        if let Some(to) = goal {
            schedule.push(
                c,
                start,
                "move",
                json!({"group":group,"destination":to,"field":field}),
                &path,
                true,
            )?;
        }
        let mut targets = Vec::new();
        for k in 0..count {
            let member_path = format!("{path}/members/{k}");
            let blank = json!({});
            let a = members.get(k).unwrap_or(&blank);
            fields(
                a,
                &member_path,
                &[
                    "at",
                    "to",
                    "name",
                    "radius",
                    "halfHeight",
                    "existing",
                    "binding",
                ],
            )?;
            let serial = actors.len() + 1;
            let label = if let Some(v) = a.get("name") {
                id(v, &format!("{member_path}/name"))?.to_owned()
            } else {
                format!("walker{serial:03}")
            };
            if names.insert(label.clone(), json!(serial)).is_some() {
                return Err(format!("{member_path}/name duplicates {label}"));
            }
            let offset = [
                (k % columns) as f64 * dx - (columns - 1) as f64 * dx / 2.,
                0.,
                -((k / columns) as f64) * dz,
            ];
            let at = if let Some(v) = a.get("at") {
                vec3(v, &format!("{member_path}/at"))?
            } else {
                local(
                    origin.ok_or_else(|| format!("{path}/from required when members omit at"))?,
                    forward,
                    offset,
                )
            };
            let r = scalar_value(a, "radius", radius, 0.01, 100., &member_path)?;
            let h = scalar_value(a, "halfHeight", half, 0., 100., &member_path)?;
            let existing = a
                .get("existing")
                .map(|v| flag(v, &format!("{member_path}/existing")))
                .transpose()?
                .unwrap_or(false);
            let mut binding = json!({"owner":if p["controller"]=="project"{1}else{0}});
            if let Some(spec) = a.get("binding") {
                fields(
                    spec,
                    &format!("{member_path}/binding"),
                    &[
                        "priority",
                        "generation",
                        "role",
                        "tags",
                        "owner",
                        "monitor",
                        "partner",
                        "footprint",
                    ],
                )?;
                typed(&c["member"], spec, &format!("{member_path}/binding"), false)?;
                for (key, x) in object(spec, &member_path)? {
                    binding[key] = x.clone();
                }
            }
            if binding["owner"] == 2 && !existing {
                return Err(format!(
                    "{member_path} needs an existing actor for passive monitoring"
                ));
            }
            if binding["owner"] == 1 && !controller {
                return Err(format!("{member_path} requires a project controller"));
            }
            if let Some(other) = binding.get("partner") {
                let other = integer(other, "partner", 0, 256)? as usize;
                if other != 0 {
                    links.insert(serial, other);
                }
            }
            binding["id"] = json!(serial);
            binding["group"] = json!(group);
            binding["slot"] = json!(k + 1);
            let shape = if h > 0. {
                json!({"type":"capsule","radius":r,"halfHeight":h})
            } else {
                json!({"type":"sphere","radius":r})
            };
            let body = json!({"kind":if controller{"kinematic"}else{"dynamic"},"shape":shape,"gravityScale":0,"friction":0,"mass":mass,"terrain":controller});
            if existing {
                bindings.insert(label.clone(), json!({"Member":binding}));
            }
            for (j, f) in spawn.iter().enumerate() {
                let g = gap((at, r), *f);
                distance = distance.min(g);
                if g < -0.0001 {
                    return Err(format!("{member_path}/at overlaps member {}", j + 1));
                }
            }
            spawn.push((at, r));
            for i in 0..3 {
                let size = r + if i == 1 { h } else { 0. };
                low[i] = low[i].min(at[i] - size);
                high[i] = high[i].max(at[i] + size);
            }
            actors.push(json!({"label":label,"id":serial,"at":at,"radius":r,"components":{"Body":body,"Extensions":{"crowds":{"Member":binding}}},"existing":existing}));
            if let Some(to) = a.get("to") {
                schedule.push(
                    c,
                    2,
                    "goal",
                    json!({"id":serial,"destination":to}),
                    &member_path,
                    true,
                )?;
            }
            if let Some(target) = goal {
                let target_offset = if offsets.is_empty() {
                    offset
                } else {
                    vec3(&offsets[k], &format!("{path}/offsets/{k}"))?
                };
                let point = local(target, forward, target_offset);
                if !offsets.is_empty() && targets.iter().any(|v| gap((point, r), *v) < -0.0001) {
                    return Err(format!("{path}/offsets/{k} overlaps another destination"));
                }
                targets.push((point, r));
                slots.push(json!({"group":group,"slot":k+1,"point":point,"radius":r}));
            }
        }
    }
    for (serial, peer) in &links {
        if *serial == *peer || links.get(peer) != Some(serial) {
            return Err(format!(
                "Member {serial} needs a distinct, reciprocal partner"
            ));
        }
    }
    schedule.extra(c, d, "events")?;
    for (k, v) in [("logical", schedule.logical), ("ambient", schedule.ambient)] {
        if let Some(x) = d.get(k) {
            if integer(x, k, 0, 10000)? != v {
                return Err(format!("{k} must agree with scheduled count {v}"));
            }
        }
    }
    schedule
        .all
        .sort_by_key(|r| r["tick"].as_u64().unwrap_or(0));
    let n = actors.len();
    let mut budget = json!({"controllers":counts,"groups":definitions.len(),"records":n,"commands":schedule.all.len(),
   "tickCalls":schedule.calls,"logical":schedule.logical,"ambient":schedule.ambient,"streams":schedule.streams,"samples":n*30,"neighbours":n*8});
    crossings::check(c, d, &schedule.all, n, &mut budget)?;
    let preview = json!({"accepted":true,"groups":groups,"names":names,"limits":limits(),"issues":[],"slots":slots,"budget":budget});
    let bounds = if n > 0 {
        json!({"min":low,"max":high})
    } else {
        Value::Null
    };
    Ok(
        json!({"actors":actors,"commands":schedule.commands,"bindings":bindings,"preview":preview,"schedule":schedule.all,
    "reservedByTick":schedule.fuel,"peakMethodFuel":schedule.fuel.values().max().copied().unwrap_or(0),
    "spawnBounds":bounds,"nearestSurfaceGapM":if distance.is_finite(){Some(distance)}else{None}}),
    )
}
