//! Compile the rig's single shared mechanical power path.
use super::*;
#[derive(Default)]
pub struct Distribution {
    pub driven: Vec<String>,
    pub shares: BTreeMap<String, f64>,
    pub motor: Value,
    pub drive: Value,
}
fn compatible(from: &str, to: &str) -> bool {
    match from {
        "engine" => matches!(to, "clutch" | "gearbox" | "differential" | "wheel"),
        "motor" => matches!(to, "gearbox" | "differential" | "wheel"),
        "clutch" => to == "gearbox",
        "gearbox" | "differential" => matches!(to, "differential" | "wheel"),
        _ => false,
    }
}
fn graph(parts: &Obj, source: &str, dist: &mut Distribution) -> R<()> {
    let mut seen = BTreeSet::new();
    let mut stack = vec![(source.to_string(), 1.)];
    while let Some((key, share)) = stack.pop() {
        let item = &parts[&key];
        let path = format!("parts/{key}");
        if !seen.insert(key.clone()) {
            return Err(format!(
                "{path} has duplicate inputs or a cycle in the power graph"
            ));
        }
        if kind(item) == "wheel" {
            dist.shares.insert(key.clone(), share);
            dist.driven.push(key);
            continue;
        }
        let outputs = item["outputs"]
            .as_array()
            .filter(|a| !a.is_empty() && a.len() <= parts.len())
            .ok_or_else(|| format!("{path}/outputs needs a list of distinct destinations"))?;
        let weights: &[Value] = match item.get("weights") {
            None => &[],
            Some(Value::Array(weights)) => weights,
            Some(_) => return Err(format!("{path}/weights needs an array")),
        };
        if !weights.is_empty() && weights.len() != outputs.len() {
            return Err(format!("{path}/weights needs one weight per output"));
        }
        let mut factors = Vec::new();
        for (i, x) in weights.iter().enumerate() {
            factors.push(number(
                x,
                &format!("{path}/weights/{i}"),
                f64::MIN_POSITIVE,
                f64::MAX,
            )?)
        }
        if factors.is_empty() {
            factors.resize(outputs.len(), 1.)
        }
        let total: f64 = factors.iter().sum();
        if !total.is_finite() {
            return Err(format!(
                "{path}/weights exceeds the numeric range. Scale all weights by the same factor"
            ));
        }
        for (i, dest) in outputs.iter().enumerate().rev() {
            let path = format!("{path}/outputs/{i}");
            let next = name(dest, &path)?;
            let target = parts
                .get(next)
                .ok_or_else(|| format!("{path} references missing part {next}"))?;
            if !compatible(kind(item), kind(target)) {
                return Err(format!(
                    "{path} cannot connect {} to {}",
                    kind(item),
                    kind(target)
                ));
            }
            stack.push((next.to_owned(), share * factors[i] / total));
        }
    }
    for (key, p) in parts {
        if powers(kind(p)) && !seen.contains(key) {
            return Err(format!("parts/{key} is disconnected from the power source"));
        }
    }
    Ok(())
}
fn gearing(d: &mut Value, g: &Value, path: &str) -> R<()> {
    let mut ratios = g["ratios"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= 8)
        .ok_or_else(|| format!("{path}/ratios requires one to eight gears"))?
        .clone();
    for (i, x) in ratios.iter().enumerate() {
        number(x, &format!("{path}/ratios/{i}"), 0.01, 100.)?;
    }
    within(g, path, "finalDrive", 0.01, 100.)?;
    within(g, path, "reverse", 0.01, 100.)?;
    let gear = within(g, path, "gear", -1., ratios.len() as f64)?;
    if gear.trunc() != gear {
        return Err(format!("{path}/gear needs an integer"));
    }
    for (k, high) in [("shiftTicks", 300), ("lockout", 600)] {
        integer(&g[k], &format!("{path}/{k}"), 0, high)?;
    }
    if !g["automatic"].is_boolean() || n(g, "upRPM") <= n(g, "downRPM") {
        return Err(format!(
            "{path} needs an automatic flag and upRPM above downRPM"
        ));
    }
    d["gearCount"] = json!(ratios.len());
    ratios.resize(8, json!(1));
    d["ratios"] = Value::Array(ratios);
    for k in [
        "automatic",
        "gear",
        "reverse",
        "finalDrive",
        "upRPM",
        "downRPM",
        "shiftTicks",
        "lockout",
    ] {
        d[k] = g[k].clone();
    }
    d["pendingGear"] = g["gear"].clone();
    Ok(())
}
pub fn route(recipe: &Value, parts: &Obj) -> R<Distribution> {
    let mut result = Distribution::default();
    let sources: Vec<_> = parts
        .iter()
        .filter(|(_, p)| matches!(kind(p), "engine" | "motor"))
        .collect();
    if sources.is_empty() {
        if let Some((key, _)) = parts.iter().find(|(_, p)| powers(kind(p))) {
            return Err(format!("parts/{key} has no power source"));
        }
        return Ok(result);
    }
    if sources.len() > 1 {
        return Err("parts allows only one source per common shaft".into());
    }
    let (source, engine) = sources[0];
    graph(parts, source, &mut result)?;
    for t in ["gearbox", "clutch"] {
        if parts.values().filter(|p| kind(p) == t).count() > 1 {
            return Err(format!("parts allows one {t} per common shaft"));
        }
    }
    let electric = kind(engine) == "motor";
    let arcade = recipe["handling"] == "arcade";
    let mut d = if arcade {
        recipe["arcade"].clone()
    } else {
        json!({})
    };
    d["model"] = json!(if arcade {
        3
    } else if electric {
        2
    } else {
        1
    });
    let gearbox = parts.iter().find(|(_, p)| kind(p) == "gearbox");
    if let Some((key, g)) = gearbox {
        gearing(&mut d, g, &format!("parts/{key}"))?;
    } else if electric {
        d["gearCount"] = json!(1);
        d["gear"] = json!(1);
        d["ratios"] = json!(vec![1; 8]);
        d["finalDrive"] = engine["reduction"].clone();
        d["automatic"] = json!(false);
        d["reverse"] = json!(1);
    }
    if let Some(clutch) = parts.values().find(|p| kind(p) == "clutch") {
        d["clutch"] = clutch["engagement"].clone();
        d["capacity"] = clutch["capacity"].clone();
    }
    if electric {
        result.motor = shown(engine, &["powerKW", "rpmLimit", "efficiency", "reduction"]);
        result.motor["motorTorque"] = engine["maxTorque"].clone();
    } else {
        let path = format!("parts/{source}");
        within(engine, &path, "inertia", 0.01, 500.)?;
        let line = engine["curve"]
            .as_array()
            .filter(|a| a.len() == 8)
            .ok_or_else(|| format!("{path}/curve needs eight RPM and torque pairs"))?;
        let mut prev = -1.;
        for (i, pair) in line.iter().enumerate() {
            let [rpm, _] = vector(pair, &format!("{path}/curve/{i}"), 0., 50000.)?;
            if rpm <= prev {
                return Err(format!("{path}/curve/{i} needs strictly increasing RPM"));
            }
            prev = rpm;
        }
        if n(engine, "redline") <= n(engine, "idleRPM") {
            return Err(format!("{path}/redline must exceed idleRPM"));
        }
        for k in ["curve", "idleRPM", "redline", "engineBrake", "inertia"] {
            d[k] = engine[k].clone();
        }
    }
    for (key, v) in parts.iter().filter(|(_, p)| kind(p) == "differential") {
        let mode = ["open", "locked", "limitedSlip"]
            .into_iter()
            .position(|m| v["mode"] == m)
            .ok_or_else(|| format!("parts/{key}/mode must be open, locked or limitedSlip"))?;
        if let Some(prev) = d.get("differential") {
            if prev != mode || n(&d, "bias") != n(v, "bias") {
                return Err(format!(
                    "parts/{key} must match differential bias and mode across axles"
                ));
            }
        }
        d["differential"] = json!(mode);
        d["bias"] = v["bias"].clone();
    }
    if gearbox.is_some() || !electric || d.get("differential").is_some() || arcade {
        result.drive = d;
    }
    Ok(result)
}
