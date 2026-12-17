//! Static checks of the directed strip contacts accepted by the simulator.
//! Live progress, release times and moving obstacles remain runtime checks.
use super::*;

#[derive(Clone, Copy)]
struct Strip {
    id: u32,
    origin: V,
    forward: V,
    radius: f64,
    half: f64,
    travel: f64,
    last: f64,
    allowance: f64,
    stride: u32,
    first_id: u32,
    count: u32,
    barrier: Option<f64>,
    nearest_edit: Option<f64>,
    occupied: Option<[f64; 2]>,
}
fn determinant(u: V, v: V) -> f64 {
    u[0] * v[2] - u[2] * v[0]
}
fn field<'a>(c: &'a Value, row: &'a Value, key: &str) -> &'a Value {
    let method = row["method"].as_str().unwrap_or_default();
    row["args"]
        .get(key)
        .unwrap_or(&c["commands"][method][key]["default"])
}

fn crossing(
    a: Strip,
    b: Strip,
    clearance: f64,
    quantum: u32,
    lanes: &mut BTreeMap<u32, Strip>,
) -> R<Value> {
    let desc = format!("Crossing {} and {}", a.id, b.id);
    if a.id == b.id || a.occupied.is_some() || b.occupied.is_some() {
        return Err(format!("{desc} needs two unassigned streams"));
    }
    let diff = delta(b.origin, a.origin);
    let sine = determinant(a.forward, b.forward);
    let cos = (a.forward[0] * b.forward[0] + a.forward[2] * b.forward[2]).abs();
    if a.stride != 1 || b.stride != 1 || diff[1].abs() > 0.02 || sine.abs() < 0.1 {
        return Err(format!(
            "{desc} needs stride 1, coplanar paths and a transverse angle"
        ));
    }
    let margin = a.radius + b.radius + clearance + 0.05;
    let mut strips = Vec::new();
    for (lane, other) in [(a, b), (b, a)] {
        let center = determinant(diff, other.forward) / sine;
        let half = (other.half + cos * lane.half + margin) / sine.abs();
        let entry = center - half;
        let exit = center + half;
        if entry <= 0.01 || exit >= lane.travel || exit + 0.02 >= lane.last + lane.allowance {
            return Err(format!(
                "{desc} lacks entry or exit clearance in stream {}",
                lane.id
            ));
        }
        if lane.barrier.is_some_and(|d| d >= entry)
            || lane.nearest_edit.is_some_and(|d| d <= exit + 0.02)
        {
            return Err(format!(
                "{desc} cannot drain stream {} at its current barrier or destination",
                lane.id
            ));
        }
        strips.push(json!({"stream":lane.id,"entry":entry,"exit":exit,"checkIndividualDestinations":exit+0.02>=lane.last}));
        lanes.insert(
            lane.id,
            Strip {
                occupied: Some([entry, exit]),
                ..lane
            },
        );
    }
    Ok(json!({"streams":[a.id,b.id],"strips":strips,"quantum":quantum}))
}

pub(super) fn check(
    c: &Value,
    d: &Value,
    rows: &[Value],
    count: usize,
    budget: &mut Value,
) -> R<()> {
    let mut lanes = BTreeMap::<u32, Strip>::new();
    let mut zones = Vec::new();
    let mut first_id = 257;
    let mut point = false;
    for row in rows {
        let method = row["method"].as_str().unwrap_or_default();
        let val = |key: &str| field(c, row, key);
        let num = |key: &str| val(key).as_f64().unwrap_or_default();
        let id = num("stream") as u32;
        let missing = || format!("{method} needs an existing stream {id}");
        match method {
            "stream" => {
                let dir = vec3(val("direction"), "stream direction")?;
                let len = dir[0].hypot(dir[2]);
                if len < 1e-7 {
                    return Err(format!("Stream {id} needs a horizontal direction"));
                }
                let step = vector::<2>(val("spacing"), "spacing", 0., 80.)?;
                let n = num("count") as u32;
                let cols = num("columns") as u32;
                let radius = num("radius");
                let travel = num("distance");
                lanes.insert(
                    id,
                    Strip {
                        id,
                        origin: vec3(val("origin"), "origin")?,
                        forward: [dir[0] / len, 0., dir[2] / len],
                        radius,
                        half: 0.5 * ((cols - 1) as f64) * step[0],
                        travel,
                        last: travel - ((n - 1) / cols) as f64 * step[1],
                        allowance: (step[1] - 2. * radius - 0.04).max(0.) * 0.62,
                        stride: num("stride") as u32,
                        first_id,
                        count: n,
                        barrier: None,
                        nearest_edit: None,
                        occupied: None,
                    },
                );
                first_id += n;
            }
            "junction" => {
                let other = num("other") as u32;
                let a = *lanes.get(&id.min(other)).ok_or_else(missing)?;
                let b = *lanes
                    .get(&id.max(other))
                    .ok_or_else(|| format!("Unknown junction arm {other}"))?;
                zones.push(crossing(
                    a,
                    b,
                    num("clearance"),
                    num("quantum") as u32,
                    &mut lanes,
                )?);
            }
            "admission" => {
                if lanes.get(&id).ok_or_else(missing)?.occupied.is_none() {
                    return Err(format!("Admission needs a junction on stream {id}"));
                }
            }
            "barrier" => {
                let lane = lanes.get_mut(&id).ok_or_else(missing)?;
                let at = num("distance");
                let closed = val("closed") == true;
                if at < lane.radius
                    || at > lane.travel
                    || (closed && lane.occupied.is_some_and(|zone| at >= zone[0]))
                {
                    return Err(format!("Barrier outside the approach to stream {id}"));
                }
                lane.barrier = closed.then_some(at);
            }
            "redirect" => {
                let lane = lanes.get_mut(&id).ok_or_else(missing)?;
                let target = num("id") as u32;
                let to = num("distance");
                if !(lane.first_id..lane.first_id + lane.count).contains(&target) {
                    return Err(format!("Traveller {target} is not in stream {id}"));
                }
                if lane.occupied.is_some_and(|zone| to <= zone[1] + 0.02) {
                    return Err(format!(
                        "Traveller {target} needs a destination beyond the junction"
                    ));
                }
                lane.nearest_edit = Some(lane.nearest_edit.unwrap_or(f64::INFINITY).min(to));
            }
            "interactionPoint" if num("point") == 1. => point = true,
            _ => (),
        }
    }
    if !zones.is_empty() {
        budget["junctions"] = Value::Array(zones);
    }
    if let Some(counter) = d.get("counter") {
        fields(counter, "counter", &["point", "dwell", "exit"])?;
        integer(&counter["point"], "counter/point", 1, 1)?;
        if d["scene"] != "junction" || !point {
            return Err("counter requires a junction project with point 1".into());
        }
        if integer(&counter["dwell"], "counter/dwell", 6, 36000)? % 6 != 0 {
            return Err("counter/dwell must be a multiple of six ticks".into());
        }
        let goals = array(counter, "exit", 256)?;
        if goals.len() != count {
            return Err("counter/exit needs a destination per physical member".into());
        }
        for (i, p) in goals.iter().enumerate() {
            vec3(p, &format!("counter/exit/{i}"))?;
        }
    }
    Ok(())
}
