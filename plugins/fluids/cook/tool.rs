//! SI fluid recipes and deterministic setup calls, independent from engine internals.
mod detail;
mod document;
use crate::host::{Files, Reply};
use document::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const PRESETS: [&str; 9] = [
    "fire", "flood", "fountain", "volcano", "vortex", "campfire", "blaze", "burst", "mud",
];
const SOLVERS: [&str; 5] = ["gas2d", "gas3d", "shallow", "flip2d", "flip3d"];
const MODES: [&str; 3] = ["visual", "gameplay", "combined"];
const INPUTS: [(&str, &str); 5] = [
    ("emitters", "emitter"),
    ("drains", "drain"),
    ("colliders", "collider"),
    ("fields", "field"),
    ("watchers", "watch"),
];
const WORK: u64 = 3_520_000;
const LIMITS: [(&str, u64); 4] = [
    ("bytes", 192 * 1024 * 1024),
    ("passes", 128),
    ("invocations", 134_217_728),
    ("vertices", 16_777_216),
];
fn preset(name: &str) -> Result<Value> {
    let text = match name {
        "fire" => include_str!("fixtures/fire.json"),
        "flood" => include_str!("fixtures/flood.json"),
        "fountain" => include_str!("fixtures/fountain.json"),
        "volcano" => include_str!("fixtures/volcano.json"),
        "vortex" => include_str!("fixtures/vortex.json"),
        "campfire" => include_str!("fixtures/campfire.json"),
        "blaze" => include_str!("fixtures/blaze.json"),
        "burst" => include_str!("fixtures/burst.json"),
        "mud" => include_str!("fixtures/mud.json"),
        _ => return Err("unknown Fluids preset".into()),
    };
    Ok(serde_json::from_str(text).expect("packaged recipe"))
}
fn stock() -> Value {
    serde_json::from_str(include_str!("fixtures/materials.json")).unwrap()
}
fn encode(name: &str) -> u32 {
    let h = name.bytes().fold(2_166_136_261u32, |h, c| {
        (h ^ c as u32).wrapping_mul(16_777_619)
    });
    (h & 0xff_ffff).max(1)
}
fn handle_id(ids: &mut BTreeMap<String, u32>, s: &str, path: &str) -> Result<u32> {
    let h = encode(s);
    if let Some((name, _)) = ids.iter().find(|(name, k)| **k == h && name.as_str() != s) {
        return Err(format!(
            "{path} has a 24-bit ID collision with {name}. Rename one entry"
        ));
    }
    ids.insert(s.to_owned(), h);
    Ok(h)
}
fn whole(v: &Value, key: &str, d: u64) -> u64 {
    v[key].as_u64().unwrap_or(d)
}
fn real(v: &Value, key: &str, d: f64) -> f64 {
    v[key].as_f64().unwrap_or(d)
}
fn enumeration(x: &Value, opts: &[&str], path: &str) -> Result<u64> {
    opts.iter()
        .position(|s| x == *s)
        .map(|n| n as u64 + 1)
        .ok_or_else(|| format!("{path} expects one of {}", opts.join(", ")))
}
fn xyz(v: &Value, key: &str, default: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| v[key][i].as_f64().unwrap_or(default[i]))
}
fn names<'a>(args: &'a Value, key: &str) -> Result<BTreeSet<&'a str>> {
    let mut entries = BTreeSet::new();
    for (i, v) in list(args, key, "args", 512)?.iter().enumerate() {
        let label = format!("args.{key}[{i}]");
        let s = id(v, &label)?;
        if !entries.insert(s) {
            return Err(format!("{label} duplicates {s}"));
        }
    }
    Ok(entries)
}
fn translate(source: &mut Value, offset: &Value) -> Result<()> {
    let shift = vector(offset, "offset", 3, -20_000., 20_000.)?;
    let apply = |v: &mut Value| -> Result<()> {
        object(v, "entry")?;
        if v.get("target").is_some() {
            return Ok(());
        }
        let mut center = if let Some(p) = v.get("center") {
            vector(p, "center", 3, -10_000., 10_000.)?
        } else {
            vec![0.; 3]
        };
        for i in 0..3 {
            center[i] += shift[i]
        }
        v["center"] = json!(center);
        Ok(())
    };
    if let Some(fields) = source.get_mut("sharedFields").and_then(Value::as_array_mut) {
        for v in fields {
            apply(v)?
        }
    }
    if let Some(rows) = source.get_mut("regions").and_then(Value::as_array_mut) {
        for row in rows {
            apply(row)?;
            for (k, _) in INPUTS {
                if let Some(entries) = row.get_mut(k).and_then(Value::as_array_mut) {
                    for v in entries {
                        apply(v)?;
                        if let Some(nozzle) = v.get_mut("nozzle") {
                            apply(nozzle)?
                        }
                    }
                }
            }
        }
    }
    Ok(())
}
fn allocations(args: &Value) -> Result<Value> {
    let empty = json!({});
    let active = args.get("active").unwrap_or(&empty);
    check_keys(
        active,
        "active",
        &["bytes", "passes", "invocations", "vertices"],
    )?;
    let mut data: Value =
        serde_json::from_str(include_str!("resources.json")).expect("resource contract");
    let mut total = json!({});
    let mut headroom = json!({});
    for (key, limit) in LIMITS {
        let required = if key == "passes" {
            data[key].as_u64()
        } else {
            data["gpu"][key].as_u64()
        }
        .unwrap_or(0);
        let n = if let Some(x) = active.get(key) {
            uint(x, &format!("active.{key}"), 0, limit)?
        } else {
            0
        };
        if n + required > limit {
            return Err(format!(
                "active.{key} plus {required} exceeds the project limit {limit}"
            ));
        }
        total[key] = json!(n + required);
        headroom[key] = json!(limit - n - required);
    }
    data["project"] = total;
    data["remaining"] = headroom;
    Ok(data)
}

struct Domain {
    solver: u64,
    mode: u64,
    plane: usize,
    spacing: [f64; 3],
    size: [f64; 3],
    cells: u64,
    particles: u64,
    work: u64,
    substeps: u64,
    channels: u64,
    limit: f64,
    delay: u64,
    initial: f64,
    speed_at_limit: f64,
}
fn grid(v: &Value, path: &str, solver: u64, mode: u64) -> Result<Domain> {
    let size = xyz(v, "size", [0.; 3]);
    let dims = xyz(v, "resolution", [0.; 3]);
    let plane = match solver {
        1 | 4 => 2,
        3 => 1,
        _ => 3,
    };
    let mut spacing = [0.; 3];
    let mut min = f32::MAX;
    let mut cells = 1u64;
    for i in 0..3 {
        let n = dims[i];
        if n.fract() != 0.
            || (if i == plane { n != 1. } else { n < 2. })
            || !(1.0..=24.0).contains(&n)
        {
            return Err(format!(
                "{path}.resolution[{i}] must match the solver plane. Use 1 on the collapsed axis and 2 to 24 elsewhere"
            ));
        }
        spacing[i] = size[i] / n;
        cells *= n as u64;
        if i != plane {
            min = min.min(size[i] as f32 / n as f32)
        }
    }
    if cells > 320 {
        return Err(format!(
            "{path}.resolution requests {cells} cells, limit 320"
        ));
    }
    let particles = whole(v, "particles", 0);
    if particles > 96 || (particles > 0) != (solver >= 4) {
        return Err(format!(
            "{path}.particles requires 1 to 96 for FLIP and 0 otherwise"
        ));
    }
    let channels = if mode == 1 {
        0
    } else {
        match solver {
            1 | 2 => 27,
            3 => 71,
            _ => 99,
        }
    };
    if whole(v, "required", 0) & !channels != 0 {
        return Err(format!("{path}.required exceeds channel mask {channels}"));
    }
    let interval = whole(v, "interval", 1);
    let iterations = whole(v, "iterations", 3);
    let max_steps = whole(v, "maxSubsteps", 1);
    let limit = real(v, "maxSpeed", 8.);
    // Round in the guest order. Taking ceil in host f64 alone fails at exact Courant boundaries.
    let substeps = ((limit as f32 * interval as f32 / (60. * min * 0.8)).ceil() as u64).max(1);
    let speed_at_limit = 48. * min as f64 * max_steps as f64 / interval as f64;
    if substeps > max_steps {
        return Err(format!(
            "{path}.maxSubsteps needs {substeps}, or reduce speed below {speed_at_limit:.5} m/s"
        ));
    }
    let unit = if solver == 3 {
        12600
    } else {
        [0, 15600, 18600, 0, 12200, 14100][solver as usize] + 900 * iterations
    };
    let work = 88000 + substeps * (unit * cells + 8300 * particles);
    let open = whole(v, "openFaces", 0);
    if plane == 1 && open & 12 != 0 || plane == 2 && open & 48 != 0 {
        return Err(format!("{path}.openFaces opens a face outside this plane"));
    }
    let terrain = v["terrain"] == true;
    if terrain && solver != 3 {
        return Err(format!("{path}.terrain requires shallow water"));
    }
    let q = v.get("rotation");
    if q.is_some_and(|q| q[0].as_f64().unwrap().abs() + q[2].as_f64().unwrap().abs() > 1e-5) {
        return Err(format!("{path}.rotation must be yaw only"));
    }
    let initial = real(v, "initialVolume", 0.);
    let delay = whole(v, "returnTicks", 0);
    if delay != 0 && (solver < 4 || interval != 1 || delay > particles) {
        return Err(format!(
            "{path}.returnTicks requires a full-rate FLIP region and one particle slot per tick"
        ));
    }
    let depth = initial as f32 / (size[0] as f32 * size[2] as f32);
    if initial > 0. && (solver < 3 || solver >= 4 && delay == 0 || depth > size[1] as f32) {
        return Err(format!(
            "{path}.initialVolume needs sufficient capacity in a shallow region or a delayed reservoir"
        ));
    }
    if !terrain {
        let slope = xyz(v, "slope", [0.; 3]);
        let axis = |i: usize| {
            let dx = size[i] as f32 / dims[i] as f32;
            let corner = if slope[i] < 0. {
                0.5
            } else {
                dims[i] as f32 - 0.5
            };
            (
                (corner * dx) * slope[i] as f32,
                size[i] as f32 * (slope[i] as f32).min(0.),
            )
        };
        let (x, a) = axis(0);
        let (z, b) = axis(2);
        if x + z - a - b + depth > size[1] as f32 {
            return Err(format!(
                "{path}.slope plus initial fill exceeds the region height at a cell center"
            ));
        }
    }
    Ok(Domain {
        solver,
        mode,
        plane,
        spacing,
        size,
        cells,
        particles,
        work,
        substeps,
        channels,
        limit,
        delay,
        initial,
        speed_at_limit,
    })
}
fn materials(source: &Value, fields: &Value) -> Result<Value> {
    let mut library = stock();
    if let Some(value) = source.get("materials") {
        let entries = object(value, "materials")?;
        if entries.len() > 64 {
            return Err("materials limit 64 custom records".into());
        }
        for (k, item) in entries {
            id(&json!(k), "material name")?;
            let path = format!("materials.{k}");
            typed(item, &fields["material"], &path, false)?;
            if item.get("region").is_some() {
                return Err(format!("{path}.region belongs to the solver"));
            }
            if library.get(k).is_none() {
                library[k] = json!({})
            }
            library[k]
                .as_object_mut()
                .unwrap()
                .extend(object(item, &path)?.clone())
        }
    }
    Ok(library)
}
fn source_input(row: &Value, method: &str, d: &Domain, path: &str) -> Result<()> {
    let speed = len(&xyz(row, "velocity", [0.; 3]));
    if speed > d.limit {
        return Err(format!("{path}.velocity exceeds maxSpeed {}", d.limit));
    }
    let draw = whole(row, "supply", 0) > 0;
    if draw && (method == "drain" || d.delay == 0) || !draw && method == "emitter" && d.delay != 0 {
        return Err(format!(
            "{path}.supply must match the delayed reservoir. Drains use supply 0"
        ));
    }
    if draw {
        let volume = real(row, "flowM3s", 0.) * d.delay as f64 / 60.;
        if volume > d.initial {
            return Err(format!(
                "{path}.supply needs at least {volume:.6} m3 before the first return"
            ));
        }
    }
    Ok(())
}
fn check_input(row: &Value, method: &str, d: &Domain, path: &str) -> Result<()> {
    let end = whole(row, "end", 0);
    if end != 0 && end < whole(row, "start", 0) {
        return Err(format!("{path}.end precedes start"));
    }
    if row["remove"] == true {
        return Err(format!("{path}.remove cannot remove an input during setup"));
    }
    match method {
        "emitter" | "drain" => source_input(row, method, d, path)?,
        "field" => {
            if len(&xyz(row, "axis", [0., 1., 0.])) < 1e-4 {
                return Err(format!("{path}.axis is too short"));
            }
            if matches!(whole(row, "kind", 1), 7 | 8) && d.solver >= 3 {
                return Err(format!("{path}.kind 7 and 8 apply to gas only"));
            }
        }
        "collider" => {
            if whole(row, "shape", 1) == 3 {
                if row.get("target").is_none() {
                    return Err(format!("{path}.target must name a box or sphere body"));
                }
            } else {
                for (i, extent) in xyz(row, "half", [0.5; 3]).into_iter().enumerate() {
                    if i != d.plane && extent * 2. < d.spacing[i] {
                        return Err(format!(
                            "{path}.half[{i}] is thinner than one cell. Use at least {} m",
                            d.spacing[i] * 0.5
                        ));
                    }
                }
            }
        }
        "watch" => {
            if d.solver < 3 {
                return Err(format!(
                    "{path} watches liquid contact. Use sample queries for gas"
                ));
            }
            if real(row, "enter", 0.6) <= real(row, "exit", 0.4) {
                return Err(format!("{path}.enter must exceed exit"));
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}
fn prepare(source: &Value, args: &Value) -> Result<(Value, Value)> {
    check_keys(
        source,
        "source",
        &["schema", "name", "regions", "sharedFields", "materials"],
    )?;
    if source["schema"] != 1 {
        return Err("Fluids expects schema 1".into());
    }
    id(&source["name"], "name")?;
    let fields = schema();
    let library = materials(source, &fields)?;
    let entities = names(args, "entities")?;
    let providers = names(args, "providers")?;
    let mut allocation = allocations(args)?;
    let mut ids = BTreeMap::new();
    let mut targets = BTreeSet::new();
    let mut region_ids = BTreeSet::new();
    let mut work = 0u64;
    let mut cells = 0;
    let mut particles = 0;
    let mut regions = Vec::new();
    let mut diagnostics = Vec::new();
    let mut calls = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let rows = list(source, "regions", "source", 2)?;
    if rows.is_empty() {
        return Err("regions needs one or two entries".into());
    }
    let shared = list(source, "sharedFields", "source", 4)?;
    let mut ground = false;
    let mut shares = Vec::new();
    let mut detailed = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        let path = format!("regions[{i}]");
        object(r, &path)?;
        let label = id(&r["id"], &format!("{path}.id"))?;
        if !region_ids.insert(label) {
            return Err(format!("{path}.id duplicates {label}"));
        }
        let region = handle_id(&mut ids, label, &path)?;
        let name = id(&r["material"], &format!("{path}.material"))?;
        let material = handle_id(&mut ids, name, &path)?;
        let mut response = library
            .get(name)
            .cloned()
            .ok_or_else(|| format!("{path}.material {name} is undefined"))?;
        if let Some(extra) = r.get("response") {
            let p = format!("{path}.response");
            typed(extra, &fields["material"], &p, false)?;
            if extra.get("region").is_some() {
                return Err(format!("{p}.region belongs to the solver"));
            }
            response
                .as_object_mut()
                .unwrap()
                .extend(object(extra, &p)?.clone());
        }
        response["region"] = json!(region);
        typed(
            &response,
            &fields["material"],
            &format!("{path}.material"),
            false,
        )?;
        let solver = enumeration(&r["solver"], &SOLVERS, &format!("{path}.solver"))?;
        let mode = if let Some(m) = r.get("mode") {
            enumeration(m, &MODES, &format!("{path}.mode"))?
        } else {
            3
        };
        for item in list(r, "requires", &path, 32)? {
            let provider = id(item, &format!("{path}.requires"))?;
            if !providers.contains(provider) {
                return Err(format!(
                    "{path}.requires {provider}. Supply a provider or an explicit boundary"
                ));
            }
        }
        if r.get("region").is_some() {
            return Err(format!("{path}.region is generated from id"));
        }
        let mut create = r.clone();
        let map = create.as_object_mut().unwrap();
        for key in [
            "id",
            "response",
            "radiator",
            "detail",
            "requires",
            "emitters",
            "drains",
            "colliders",
            "fields",
            "watchers",
        ] {
            map.remove(key);
        }
        create["region"] = json!(region);
        create["solver"] = json!(solver);
        create["mode"] = json!(mode);
        create["material"] = json!(material);
        typed(&create, &fields["create"], &path, false)?;
        if r.get("size").is_none() || r.get("resolution").is_none() {
            return Err(format!("{path} requires explicit size and resolution"));
        }
        let d = grid(r, &path, solver, mode)?;
        cells += d.cells;
        particles += d.particles;
        work += d.work;
        if work > WORK {
            return Err(format!(
                "{path} raises estimated work to {work}, limit {WORK}. Reduce resolution, particles or iterations"
            ));
        }
        if r["terrain"] == true {
            ground = true;
            warnings.push(format!("{path}.terrain requires ground coverage and sufficient freeboard at every cell in the actual project"))
        }
        regions.push(json!({"region":region,"material":material,"mode":d.mode,"solver":d.solver,"cells":d.cells,"spacing":d.spacing,
     "substeps":d.substeps,"work":d.work,"channels":d.channels}));
        calls.push(json!({"method":"create","args":create}));
        calls.push(json!({"method":"material","args":response}));
        if let Some(config) = r.get("radiator") {
            let label = format!("{path}.radiator");
            typed(config, &fields["radiator"], &label, false)?;
            if mode != 3 || solver > 2 {
                return Err(format!("{label} requires gas2d or gas3d in combined mode"));
            }
            if config.get("region").is_some() || !config["enabled"].is_boolean() {
                return Err(format!(
                    "{label} requires explicit enabled. Its region comes from the owner"
                ));
            }
            let mut params = config.clone();
            params["region"] = json!(region);
            calls.push(json!({"method":"radiator","args":params}));
        }
        let mut fine = Value::Null;
        if let Some(config) = r.get("detail") {
            let label = format!("{path}.detail");
            detail::check(config, &fields["detail"], solver, mode, &label)?;
            if config["enabled"] == true {
                let share = detail::share(config, &mut shares, &label)?;
                let capacity = real(config, "capacity", 0.);
                fine = detail::plan(d.size, solver >= 3, share, capacity, d.initial);
                fine["region"] = json!(region);
                detailed.push(fine.clone());
            }
            let mut params = config.clone();
            params["region"] = json!(region);
            calls.push(json!({"method":"detail","args":params}));
        }
        let streams = list(r, "emitters", &path, 4)?.len();
        if streams + list(r, "drains", &path, 4)?.len() > 4 {
            return Err(format!("{path}.emitters and drains share four slots"));
        }
        if d.delay != 0 && streams > 1 {
            return Err(format!(
                "{path}.emitters allows one delayed reservoir supply"
            ));
        }
        let mut custom = false;
        let mut seen = BTreeSet::new();
        let mut inlet = 0.;
        let mut outlet = 0.;
        for (group, method) in INPUTS {
            let local = list(r, group, &path, 4)?;
            let common = if method == "field" { shared } else { &[] };
            if local.len() + common.len() > 4 {
                return Err(format!(
                    "{path}.fields including sharedFields exceeds four entries"
                ));
            }
            for (j, raw) in common.iter().chain(local).enumerate() {
                let key = if j < common.len() {
                    format!("sharedFields[{j}]")
                } else {
                    format!("{path}.{group}[{}]", j - common.len())
                };
                let name = id(&raw["id"], &format!("{key}.id"))?;
                let handle = handle_id(&mut ids, name, &key)?;
                if !seen.insert((if group == "drains" { "emitters" } else { group }, handle)) {
                    return Err(format!("{key}.id duplicates {name} in this input group"));
                }
                if raw.get("region").is_some() {
                    return Err(format!("{key}.region is set by the parent region"));
                }
                let mut row = raw.clone();
                let nozzle = row.as_object_mut().and_then(|o| o.remove("nozzle"));
                if nozzle.is_some() && (method != "emitter" || r.get("detail").is_none()) {
                    return Err(format!(
                        "{key}.nozzle shapes the detailed stream of an emitter. Set detail on its region"
                    ));
                }
                row["id"] = json!(handle);
                row["region"] = json!(region);
                typed(&row, &fields[method], &key, false)?;
                check_input(&row, method, &d, &key)?;
                if let Some(target) = raw.get("target") {
                    let entity = id(target, &format!("{key}.target"))?;
                    if args.get("entities").is_some() && !entities.contains(entity) {
                        return Err(format!("{key}.target {entity} missing from entities"));
                    }
                    targets.insert(entity);
                    if method == "collider" && whole(raw, "shape", 1) == 3 {
                        warnings.push(format!("{key}.target {entity} must have a box or sphere body at least one cell thick"))
                    }
                }
                if method == "field" && row["kind"] == 9 {
                    if custom {
                        return Err(format!(
                            "{key}.kind allows only one custom field per region"
                        ));
                    }
                    custom = true;
                }
                if method == "emitter" {
                    inlet += real(&row, "flowM3s", 0.)
                }
                if method == "drain" {
                    outlet += real(&row, "flowM3s", 0.)
                }
                if method == "emitter" && detail::covered(r, &row, d.solver) == Some(0) {
                    warnings.push(format!("{key} covers no cell center, so its whole flow becomes overflow. Raise half to at least half a cell or use shape 1. A nozzle can keep the detailed stream small"));
                }
                calls.push(json!({"method":method,"args":row}));
                if let Some(mut nozzle) = nozzle {
                    let label = format!("{key}.nozzle");
                    if nozzle.get("region").is_some() || nozzle.get("source").is_some() {
                        return Err(format!(
                            "{label} takes its region and source from the emitter"
                        ));
                    }
                    if nozzle["remove"] == true {
                        return Err(format!(
                            "{label}.remove cannot remove a nozzle during setup"
                        ));
                    }
                    typed(&nozzle, &fields["nozzle"], &label, false)?;
                    nozzle["region"] = json!(region);
                    nozzle["source"] = json!(handle);
                    calls.push(json!({"method":"nozzle","args":nozzle}));
                }
            }
        }
        let volume = d.size.iter().product::<f64>();
        let fill = (d.solver == 3 && inlet > outlet && (volume - d.initial) > 0.)
            .then(|| (volume - d.initial) / (inlet - outlet));
        if !fine.is_null() && d.solver >= 3 && inlet > outlet {
            let room = real(&fine["standard"], "capacityM3", 0.);
            let compact = real(&fine["compact"], "capacityM3", 0.);
            let seconds = (room.min(compact) - d.initial).max(0.) / (inlet - outlet);
            fine["secondsToCapacity"] = json!(seconds);
            if seconds < 5. {
                warnings.push(format!("{path}.detail draws all of the liquid for {seconds:.1} s at full rate. Raise capacity for coarser particles that hold more"));
            }
        }
        let interval = whole(r, "interval", 1);
        let density = real(&response, "density", 1000.);
        diagnostics.push(json!({"name":label,"solver":r["solver"],"boxVolumeM3":volume,
       "initialLiquidM3":d.initial,"initialLiquidKg":density*d.initial,
       "flatInitialDepthM":(d.solver==3).then(||d.initial/(d.size[0]*d.size[2])),
       "requestedInM3s":inlet,"requestedDrainM3s":outlet,"flatFillSecondsAtFullRate":fill,
       "firstReturnSupplyM3":inlet*(d.delay as f64/60.),
       "courantSpeedLimitMps":d.speed_at_limit,"stepSeconds":interval as f64/(60.*d.substeps as f64),
       "resolvedHz":60./interval as f64}));
        if !fine.is_null() {
            diagnostics.last_mut().unwrap()["detail"] = fine;
        }
    }
    if !targets.is_empty() && args.get("entities").is_none() {
        warnings.push("Supply entities to verify target names before installation".into())
    }
    allocation["cells"] = json!(cells);
    allocation["particles"] = json!(particles);
    allocation["work"] = json!(work);
    allocation["remaining"]["work"] = json!(WORK - work);
    if !detailed.is_empty() {
        allocation["detail"] = json!(detailed);
    }
    let fingerprint = digest(source);
    let mut plan = json!({"version":1,"ok":true,"issues":[],"ids":ids,"regions":regions,"calls":calls,"allocation":allocation,
    "documentSha256":fingerprint,"requiredEntities":targets,"requiresTerrain":ground});
    if !ground && targets.is_empty() {
        let setup: Vec<_> = calls
            .iter()
            .map(|row| json!({"tick":1,"method":row["method"],"args":row["args"]}))
            .collect();
        plan["probe"] = json!({"id":"fluids","case":{"ticks":3,"seed":41,"calls":setup}});
    }
    let report = json!({"ok":true,"issues":[],"warnings":warnings,"documentSha256":fingerprint,
    "ids":ids,"allocation":allocation,"regions":regions,"diagnostics":diagnostics,"requiredEntities":targets,
    "requiresTerrain":ground,"standaloneProbe":plan.get("probe").is_some(),
    "forecast":"Full-rate requests before ramp, pulses, blocked cells, loss, overflow or supply limits. Fill time assumes an empty flat bed without obstacles. Actual transfer requires a running guest."});
    Ok((report, plan))
}

pub fn handle(method: &str, args: &Value, files: &Files) -> Reply {
    if method == "describe" {
        check_keys(args, "args", &[])?;
        if !files.is_empty() {
            return Err("describe takes no files".into());
        }
        return Ok((
            json!({"id":"fluids","documents":notes(),"presets":PRESETS,"example":preset("flood")?,
    "materials":stock(),"fields":schema(),"resources":allocations(&json!({}))?,"solvers":SOLVERS,"modes":MODES,
    "thermal":"Optional region.radiator requires explicit enabled, a combined gas layer, and lights.write. Heat is normalized and fullHeatK sets the temperature at 1.0.",
    "detail":"Optional region.detail requires explicit enabled and gas3d, shallow or flip3d. It adds a presentation-only GPU simulation that follows the committed region. An emitter's nozzle places its detailed stream. Two detailed regions both need share 2. report.diagnostics shows the grid and capacity for Standard and Compact.",
    "units":"SI world XYZ in metres. A linked center is local to its target. Solver interval and return delay use 60 Hz ticks.",
    "limits":{"regions":2,"perRegion":{"particles":96,"cells":320,"emittersPlusDrains":4,"colliders":4,"fields":4,"watchers":4},"work":WORK},
    "context":"entities optionally verifies target names. Supply providers for declared requirements and active for existing GPU allocations. Override materials using source.materials, then region.response.",
    "execution":"Issue plan.calls in order through public Psychoscript at tick 1. A plugin.run probe is included when neither external transforms nor terrain are required.",
    "methods":serde_json::from_str::<Value>(include_str!("tools.json")).unwrap()}),
            vec![],
        ));
    }
    if !matches!(
        method,
        "create" | "edit" | "translate" | "validate" | "budget" | "compile"
    ) {
        return Err(format!("unknown method {method}"));
    }
    let mut keys = vec!["preset", "source", "entities", "providers", "active"];
    if method == "edit" {
        keys.extend(["ops", "expected"])
    }
    if method == "translate" {
        keys.extend(["offset", "expected"])
    }
    check_keys(args, "args", &keys)?;
    let mut source = if let Some(value) = args.get("preset") {
        if args.get("source").is_some() || !files.is_empty() {
            return Err("choose one preset or source".into());
        }
        preset(value.as_str().ok_or("preset expects a string")?)?
    } else if method == "create" && args.get("source").is_none() && files.is_empty() {
        preset("flood")?
    } else {
        read(args, files)?
    };
    normalize(&mut source);
    if method == "edit" {
        source = patch(source, args)?
    }
    if method == "translate" {
        if let Some(expected) = args.get("expected") {
            if expected != &digest(&source) {
                return Err("expected differs from source fingerprint".into());
            }
        }
        translate(&mut source, &args["offset"])?;
        normalize(&mut source);
    }
    let (report, plan) = match prepare(&source, args) {
        Ok(pair) => pair,
        Err(issue) if method == "validate" => {
            return Ok((json!({"ok":false,"issues":[issue]}), vec![]));
        }
        Err(issue) => return Err(issue),
    };
    let mut outputs = vec![];
    if matches!(method, "create" | "edit" | "translate") {
        outputs.push(product("source", &source)?)
    }
    if matches!(method, "create" | "edit" | "translate" | "compile") {
        outputs.push(product("plan", &plan)?)
    }
    Ok((report, outputs))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stock_inputs() {
        for name in PRESETS {
            let detailed = PRESETS.iter().position(|x| *x == name) > Some(4);
            let (r, p) = prepare(&preset(name).unwrap(), &json!({"entities":["baffle"]})).unwrap();
            assert_eq!(r["ok"], true);
            assert_eq!(p["probe"].is_object(), name != "fire");
            assert!(p["allocation"]["work"].as_u64().unwrap() <= WORK);
            assert_eq!(p["allocation"].get("detail").is_some(), detailed);
            assert!(
                !r["warnings"].to_string().contains("covers no cell"),
                "{name}"
            );
        }
    }
    #[test]
    fn stability() {
        let mut v = preset("fountain").unwrap();
        v["regions"][0]["initialVolume"] = json!(0.001);
        assert!(prepare(&v, &json!({})).unwrap_err().contains("supply"));
        let mut v = preset("fire").unwrap();
        v["regions"][0]["required"] = json!(4);
        assert!(prepare(&v, &json!({})).unwrap_err().contains("required"));
    }
    #[test]
    fn relative() {
        let mut v = preset("fire").unwrap();
        translate(&mut v, &json!([2, 3, -1])).unwrap();
        assert_eq!(v["regions"][0]["center"], json!([2., 5., -1.]));
        assert!(v["regions"][0]["colliders"][0].get("center").is_none());
        assert!(v.get("sharedFields").is_none());
    }
}
