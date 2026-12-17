//! Record layout selection, admission forecast and stationary aerodynamic loads.
use super::*;
use mesh::Mesh;
use panels::Pattern;

fn references(fabric: &Value, anchors: &Value) -> BTreeSet<String> {
    [&fabric["supports"], &anchors["targets"]]
        .iter()
        .filter_map(|a| a.as_array())
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect()
}

pub(super) fn budget(m: &Mesh, p: &Pattern, anchors: &Value) -> ResultOf<Value> {
    let s = &p.solver;
    let f = &p.fabric;
    let authority = s["authority"] != false;
    let transfer = f["transfer"].as_f64().unwrap_or(0.) > 0.
        || s["returnImpulse"].as_f64().unwrap_or(0.) > 0.
        || anchors["auto"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x == true);
    if !authority && transfer {
        return problem(
            "solver.authority",
            "reaction forces require an authoritative surface",
        );
    }
    let reduced = !authority && s["quality"].as_u64().unwrap_or(0) > 0;
    let steps = if reduced {
        1
    } else {
        integer(s, "substeps", 2, 1, 4)?
    };
    let iterations = if reduced {
        1
    } else {
        integer(s, "iterations", 2, 1, 6)?
    };
    let n = m.xyz.len();
    let triangles = m.faces.len();
    let seams = m.stitches["count"].as_u64().unwrap() as usize;
    let obstacles = usize::from(f["collideOwner"] == true)
        + f["supports"]
            .as_array()
            .map_or(0, |list| list.iter().filter(|x| !x.is_null()).count());
    let scene = usize::from(s["sceneContact"] == true);
    let continuous = usize::from(s["continuous"] == true);
    let paired = usize::from(s["selfContact"] == true);
    // The engine checks each active panel against the aggregate scene budget.
    let contacts = integer(s, "contactBudget", 64, 1, 256)?;
    let work = 68000
        + contacts.saturating_sub(128) * 3200
        + n * 4800
        + triangles * 1950
        + steps * iterations * (m.links.len() * 520 + m.hinges.len() * 770 + seams * 500)
        + steps
            * (n * (1300 + obstacles * (640 + continuous * 1400) + scene * 850)
                + continuous * obstacles * (n * 170 + triangles * 1380)
                + paired * n * triangles * 780);
    let casts = steps * n * scene;
    if work > 3_850_000 {
        return problem(
            "solver",
            format!(
                "work {work} exceeds 3850000. Reduce resolution, selfContact, iterations or substeps"
            ),
        );
    }
    if casts > 128 {
        return problem(
            "solver.sceneContact",
            format!("{casts} scene casts exceed 128. Reduce substeps or resolution"),
        );
    }
    let active = s["active"] != false;
    Ok(
        json!({"active":active,"work":if active{work}else{0},"activeWork":work,
        "contactCapacity":if active{contacts}else{0},"activeContactCapacity":contacts,
        "sceneCasts":if active{casts}else{0},"activeSceneCasts":casts,
        "substeps":steps,"iterations":iterations,"obstacles":obstacles,"authority":authority,
        "transfer":transfer,"scope":"One surface. The running scene shares work, cast and vertex limits. Work is not measured Wasm fuel."}),
    )
}

pub(super) fn records(
    m: &Mesh,
    p: &Pattern,
    anchors: &Value,
    textile: &Value,
    controls: &Value,
    doc: &Value,
) -> ResultOf<(Value, &'static str)> {
    let fits = m.xyz.len() <= 16
        && m.faces.len() <= 24
        && m.links.len() <= 40
        && m.hinges.len() <= 36
        && anchors["count"].as_u64().unwrap() <= 4
        && m.stitches["count"].as_u64().unwrap() <= 8
        && m.render["vertices"].as_u64().unwrap() <= 64
        && m.render["triangles"].as_u64().unwrap() <= 64;
    let compact = match option(doc, "compact", "auto")? {
        "auto" => fits,
        "mini" if fits => true,
        "full" => false,
        "mini" => return problem("compact", "surface exceeds mini capacities"),
        _ => return problem("compact", "choose auto, mini or full"),
    };
    let mut records = json!({"Fabric":p.fabric});
    for (id, payload) in [
        ("Surface", &m.surface),
        ("Textile", textile),
        ("Render", &m.render),
        ("Anchors", anchors),
        ("Stitches", &m.stitches),
    ] {
        if payload.get("count").is_some_and(|count| count == 0) {
            continue;
        }
        if compact {
            let key = format!("Mini{id}");
            let mut value = payload.clone();
            let map = value.as_object_mut().unwrap();
            if id == "Render" {
                map.remove("mapB");
            }
            for (field, limit) in object(&controls[&key], &key)? {
                if let Some(list) = map.get_mut(field).and_then(Value::as_array_mut) {
                    list.truncate(limit.as_u64().unwrap() as usize);
                }
            }
            records[key] = value;
        } else {
            records[id] = payload.clone();
        }
    }
    Ok((records, if compact { "mini" } else { "full" }))
}

pub(super) fn probe(
    p: &Pattern,
    anchors: &Value,
    records: &Value,
    cost: &Value,
    report: &mut Value,
) -> Option<Value> {
    let targets = references(&p.fabric, anchors);
    report["dependencies"] = json!(targets);
    if !targets.is_empty() || cost["transfer"] == true || cost["active"] == false {
        report["probeAvailable"] = json!(false);
        report["probeReason"] = json!(
            "Use a project scene for external dependencies, reaction forces or inactive panels."
        );
        return None;
    }
    let mut entity = json!({"id":"rig","at":[0,3,0],"components":records});
    if p.fabric["collideOwner"] == true {
        entity["body"] =
            json!({"kind":"static","shape":{"type":"capsule","radius":0.282,"halfHeight":0.365}});
    }
    report["probeAvailable"] = json!(true);
    Some(
        json!({"id":"cloth","case":{"ticks":3,"terrain":{"form":"flat","water":"dry"},
        "entities":[entity],"calls":[{"tick":3,"method":"budget","args":{"target":"rig"}}]}}),
    )
}

// Loads assume a stationary unoccluded surface. The first-tick estimate also
// applies the guest's implicit drag factor at the default 60 Hz interval.
pub(super) fn load(p: &Pattern, m: &Mesh, textile: &Value, input: &Value) -> ResultOf<Value> {
    let wind = vecn::<3>(input, "wind", -48., 48.)?;
    if length(wind) > 48. {
        return problem("wind", "magnitude exceeds 48 m/s");
    }
    let q = rotation(p.fabric.get("orientation"))?;
    let origin = p
        .fabric
        .get("offset")
        .map(|v| point(v, "fabric.offset"))
        .transpose()?
        .unwrap_or([0.; 3]);
    let pressure = numeric(&p.fabric, "pressure", 1.18, 0., 3.)?;
    let skin = numeric(&p.fabric, "skin", 0.03, 0., 0.45)?;
    let lift = numeric(&p.solver, "lift", 0., -3., 3.)?;
    let mut force = [0.; 3];
    let mut torque = [0.; 3];
    let mut first = [0.; 3];
    let mut area_normal = 0.;
    for (&[i, j, k], &area) in m.faces.iter().zip(&m.areas) {
        let [a, b, c] = [i, j, k].map(|v| rotate(m.xyz[v], q));
        let normal = mul(cross(sub(b, a), sub(c, a)), 0.5 / area);
        let vn = dot(wind, normal);
        let tangent = sub(wind, mul(normal, vn));
        let vt = length(tangent);
        let k0 = 0.6125 * pressure * vn.abs();
        let k1 = 0.6125 * skin * vt;
        let lift_axis = sub(mul(normal, dot(wind, wind)), mul(wind, vn));
        let lift_load = mul(
            lift_axis,
            0.6125 * lift * vn * vt / length(lift_axis).max(1e-12),
        );
        let rho = [i, j, k]
            .iter()
            .map(|&v| textile["fabric"][v][0].as_f64().unwrap())
            .sum::<f64>()
            / 3.;
        let resultant = |dt: f64| {
            let push = mul(normal, vn * k0 / (1. + dt * k0 / rho));
            let drag = mul(tangent, k1 / (1. + dt * k1 / rho));
            mul(add(add(push, drag), lift_load), area)
        };
        let f = resultant(0.);
        let center = add(origin, mul(add(a, add(b, c)), 1. / 3.));
        force = add(force, f);
        torque = add(torque, cross(center, f));
        first = add(first, resultant(1. / 60.));
        area_normal += area * vn.abs() * k0;
    }
    Ok(json!({"windMps":wind,"forceN":force,"torqueNm":torque,
         "firstTick60HzN":first,"meanAbsPressurePa":area_normal/m.areas.iter().sum::<f64>(),
         "reference":"Fixed rest mesh, owner at origin with identity rotation. Uniform air. No shelter, gravity, motion, contact, or weather field."}))
}
