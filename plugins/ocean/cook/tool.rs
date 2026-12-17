//! Pure document preparation. Execution belongs to Psychoscript and the public guest.
mod document;
use crate::host::{Files, Reply};
use document::*;
use serde_json::{Value, json};
use std::{collections::BTreeSet, f64::consts::TAU};

const SWITCHES: [&str; 9] = [
    "whitecaps",
    "surf",
    "hullWake",
    "ripples",
    "crestSpray",
    "rockSpray",
    "bowSpray",
    "sternSpray",
    "bathymetry",
];
fn presets() -> Value {
    serde_json::from_str(include_str!("presets.json")).unwrap()
}
fn preset(name: &str) -> Result<Value> {
    let sea = presets().get(name).cloned().ok_or("unknown Ocean preset")?;
    let mut v = json!({"schema":1,"name":name,"sea":sea,"hulls":[],"rocks":[],"ripples":[]});
    if matches!(name, "passage" | "crossing") {
        v["hulls"] = json!([{"id":"packet","center":[0,0,0],"massKg":138000,"halfExtents":[8,3,2.5],"velocity":[5,0,0],"hull":{}}]);
    }
    if name == "shore" {
        v["rocks"] = json!([{"id":"reef","center":[-8,0,2],"radius":1.9,"top":1.25}]);
        v["ripples"] = json!([{"tick":2,"point":[8,4.25],"amplitude":0.46,"radius":0.56},
                       {"tick":2,"point":[11,4.25],"amplitude":0.46,"radius":0.56}]);
    }
    Ok(v)
}
fn val(v: &Value) -> f64 {
    v.as_f64().unwrap_or_default()
}
fn opt(v: &Value, k: &str, default: f64) -> f64 {
    v[k].as_f64().unwrap_or(default)
}
fn swell(v: &Value) -> Value {
    let x = val(&v[0]);
    let z = val(&v[1]);
    let length = x.hypot(z);
    let requested = val(&v[3]).clamp(4., 192.);
    let amplitude = val(&v[2]).clamp(0., 24.);
    if length <= 1e-6 || amplitude == 0. {
        return json!({"active":false,"varianceM2":0});
    }
    let patch = if requested < 12.8 { 48. } else { 192. };
    let r = (patch / requested).min(if patch == 48. { 11.25 } else { 15. });
    let i = (x / length * r).round();
    let j = (z / length * r).round();
    let wavelength = patch / i.hypot(j);
    let period = (TAU * wavelength / 9.81).sqrt();
    json!({"active":true,"tileM":patch,"bin":[i as i32,j as i32],"amplitudeM":amplitude,
    "wavelengthM":wavelength,"periodS":period,"phaseSpeedMps":wavelength/period,
    "steepness":TAU*amplitude/wavelength,"varianceM2":amplitude*amplitude/2.})
}
fn spectrum(sea: &Value, args: &Value) -> Result<Value> {
    let mut x = val(&sea["wind"][0]);
    let mut z = val(&sea["wind"][1]);
    let d = x.hypot(z);
    let direction = if d <= 1e-6 { [-1., 0.] } else { [x / d, z / d] };
    let mix = val(&sea["weather"]);
    let scaled = if let Some(a) = args.get("weatherWind") {
        number(a, "weatherWind", -10., 10.)? * 5.
    } else {
        d
    };
    let air = if let Some(a) = args.get("volumeVelocity") {
        vector(a, "volumeVelocity", 2, -256., 256.)?
    } else {
        vec![0.; 2]
    };
    x += mix * (scaled * direction[0] + air[0] - x);
    z += mix * (scaled * direction[1] + air[1] - z);
    let speed = x.hypot(z);
    let u = if speed <= 1e-6 { 0. } else { speed.min(50.) };
    let scale = u / speed.max(1e-12);
    let fetch = val(&sea["fetch"]);
    let mut variance = 0.;
    let mut resolved = 0.;
    let mut peak = 0.;
    if u > 0.05 {
        let a = 0.076 * (u * u / (9.81 * fetch)).powf(0.22);
        peak = 22. * (9.81 * 9.81 / (u * fetch)).cbrt();
        let start = (9.81 * TAU * 0.65 / 192.).sqrt();
        let end = (9.81 * TAU * 54. / 8.).sqrt();
        let width = (end - start) / 4096.;
        for i in 0..4096 {
            let w = start + (i as f64 + 0.5) * width;
            let sigma = if w < peak { 0.07 } else { 0.09 };
            let bell = (-0.5 * ((w - peak) / (sigma * peak)).powi(2)).exp();
            let e = a * 9.81 * 9.81 / w.powi(5)
                * (-1.25 * (peak / w).powi(4)).exp()
                * 3.3_f64.powf(bell)
                * width;
            variance += e;
            if w * w < 9.81 * TAU / 4. {
                resolved += e;
            }
        }
    }
    let waves = [swell(&sea["swellA"]), swell(&sea["swellB"])];
    let independent = variance + waves.iter().map(|v| val(&v["varianceM2"])).sum::<f64>();
    Ok(
        json!({"effectiveWindMps":[x*scale,z*scale],"clipped":speed>50.,"windSpeedMps":u,
    "windVarianceM2":variance,"windLongVarianceM2":resolved,
    "peakPeriodS":if peak>0.{Some(TAU/peak)}else{None},"swells":waves,
    "estimatedSignificantHeightM":4.*independent.sqrt(),
    "assumption":"Finite-band JONSWAP plus independent swells. Missing weatherWind preserves authored wind. No Atmosphere sample or local depth correction."}),
    )
}

fn trim(row: &Value, hull: &Value, path: &str) -> Result<Value> {
    let ext = vector(
        &row["halfExtents"],
        &format!("{path}.halfExtents"),
        3,
        0.01,
        1000.,
    )?;
    let [l, h, b] = if hull["bowMinusZ"] == true {
        [ext[2], ext[1], ext[0]]
    } else {
        [ext[0], ext[1], ext[2]]
    };
    let rho = opt(hull, "density", 1025.);
    let mass = number(&row["massKg"], &format!("{path}.massKg"), 0.001, 1e8)?;
    let mut columns = vec![];
    if let Some(raw) = hull["columns"].as_array() {
        for (i, q) in raw.iter().enumerate() {
            let x = val(&q[0]);
            let y = val(&q[1]);
            let z = val(&q[2]);
            let area = val(&q[3]);
            if area < 0. {
                return Err(format!("{path}.hull.columns[{i}] area must be nonnegative"));
            }
            if area < 1e-8 {
                continue;
            }
            let cap = val(&hull["heights"][i]);
            columns.push([x, y, z, area, if cap > 0. { cap } else { 2. * h }]);
        }
        if columns.is_empty() {
            return Err(format!(
                "{path}.hull.columns needs a positive area or omit the array for the default hull"
            ));
        }
    } else {
        if hull.get("heights").is_some() {
            return Err(format!("{path}.hull.heights needs custom columns"));
        }
        for (i, s) in [0.66, 0.80, 0.91, 0.83, 0.64, 0.34].into_iter().enumerate() {
            let x = (i as f64 / 3. - 5. / 6. + 0.088545226) * l;
            let keel = -h * [0.60, 0.84, 0.95, 0.94, 0.76, 0.49][i];
            for side in [-1., 1.] {
                columns.push([x, keel, side * b * s * 0.57735026, l * b * s / 3., h - keel]);
            }
        }
    }
    let capacity: f64 = columns.iter().map(|q| q[3] * q[4]).sum();
    let required = mass / rho;
    let min = columns.iter().map(|q| q[1]).fold(f64::INFINITY, f64::min);
    let mut lo = min;
    let mut hi = columns
        .iter()
        .map(|q| q[1] + q[4])
        .fold(f64::NEG_INFINITY, f64::max);
    let volume = |level: f64| -> f64 {
        columns
            .iter()
            .map(|q| q[3] * (level - q[1]).clamp(0., q[4]))
            .sum()
    };
    for _ in 0..55 {
        let mid = (lo + hi) * 0.5;
        if volume(mid) < required {
            lo = mid
        } else {
            hi = mid
        }
    }
    let mut center = [0.; 3];
    let mut origin_center = [0.; 3];
    let mut origin_forces = Vec::new();
    let at_origin = volume(0.);
    let mut plane = 0.;
    let mut loads = vec![];
    let actual = volume(hi);
    for &[x, y, z, area, height] in &columns {
        let depth = (hi - y).clamp(0., height);
        let displaced = area * depth;
        if depth > 0. && depth < height {
            plane += area
        }
        for (a, b) in center.iter_mut().zip([x, y + 0.5 * depth, z]) {
            *a += b * displaced / actual.max(1e-10);
        }
        loads.push(displaced * rho * 9.81);
        let base_depth = (-y).clamp(0., height);
        let base_area = base_depth * area;
        origin_forces.push(base_area * rho * 9.81);
        for (a, b) in origin_center.iter_mut().zip([x, y + base_depth * 0.5, z]) {
            *a += b * base_area / at_origin.max(1e-10);
        }
    }
    let afloat = required < capacity;
    Ok(
        json!({"id":row["id"],"canFloat":afloat,"densityKgM3":rho,"massKg":mass,"capacityM3":capacity,
    "displacementAtOriginM3":at_origin,"centerAtOriginM":(at_origin>0.).then_some(origin_center),"forcesAtOriginN":origin_forces,"requiredM3":required,"reserveM3":capacity-required,
    "maxMassKg":capacity*rho,"reserveKg":capacity*rho-mass,"waterplaneM2":plane,"centerLocalM":center,
    "originAboveWaterM":afloat.then_some(-hi),"draftM":afloat.then_some(hi-min),
    "columnForcesN":loads,"heaveStiffnessNPerM":plane*rho*9.81}),
    )
}
fn analyse(v: &Value, args: &Value) -> Result<Value> {
    check_keys(
        v,
        "source",
        &["schema", "name", "sea", "hulls", "rocks", "ripples"],
    )?;
    if v["schema"] != 1 {
        return Err("Ocean expects schema 1".into());
    }
    id(&v["name"], "name")?;
    let fields = schema();
    let sea = &v["sea"];
    typed(sea, &fields["configure"], "sea", true)?;
    let spectrum = spectrum(sea, args)?;
    let mut alerts = vec![];
    let flags = sea["sources"].as_u64().unwrap();
    let active: Vec<_> = SWITCHES
        .iter()
        .enumerate()
        .filter_map(|(i, n)| (flags & (1 << i) != 0).then_some(*n))
        .collect();
    if spectrum["clipped"] == true {
        alerts.push("Wind speed is limited to 50 m/s".to_string());
    }
    for (i, key) in ["swellA", "swellB"].into_iter().enumerate() {
        if !(0.0..=24.0).contains(&val(&sea[key][2])) || !(4.0..=192.0).contains(&val(&sea[key][3]))
        {
            alerts.push(format!(
                "sea.{key} amplitude clips to [0,24] and wavelength to [4,192] m"
            ))
        }
        if val(&spectrum["swells"][i]["steepness"]) > 0.44 {
            alerts.push(format!(
                "sea.{key} exceeds the usual deep-water breaking steepness"
            ))
        }
    }
    let mut seen = BTreeSet::new();
    let mut entities = vec![];
    let mut config = vec![];
    let mut hydro = vec![];
    let level = val(&sea["level"]);
    let bottom = level - 12.;
    for (group, limit) in [("hulls", 4), ("rocks", 8)] {
        for (i, entry) in list(v, group, "source", limit)?.iter().enumerate() {
            let path = format!("{group}[{i}]");
            let name = id(&entry["id"], &format!("{path}.id"))?;
            if !seen.insert(name) {
                return Err(format!("{path}.id duplicates {name}"));
            }
            let xyz = vector(
                &entry["center"],
                &format!("{path}.center"),
                3,
                -10000.,
                10000.,
            )?;
            if xyz[0].abs().max(xyz[2].abs()) > 57.5 {
                alerts.push(format!(
                    "{name} is near or outside the local interaction patch"
                ))
            }
            let at = [xyz[0], xyz[1] - bottom, xyz[2]];
            if group == "rocks" {
                check_keys(entry, &path, &["id", "center", "radius", "top"])?;
                let rock = json!({"radius":entry["radius"],"top":entry["top"]});
                typed(&rock, &fields["Rock"], &path, true)?;
                entities.push(json!({"id":name,"at":at,"components":{"Rock":rock}}));
                config.push(json!({"id":name,"center":xyz,"Extensions":{"ocean":{"Rock":rock}}}));
            } else {
                check_keys(
                    entry,
                    &path,
                    &["id", "center", "velocity", "halfExtents", "massKg", "hull"],
                )?;
                let velocity = if let Some(q) = entry.get("velocity") {
                    vector(q, &format!("{path}.velocity"), 3, -120., 120.)?
                } else {
                    vec![0.; 3]
                };
                let hull = entry.get("hull").cloned().unwrap_or(json!({}));
                typed(&hull, &fields["Hull"], &format!("{path}.hull"), false)?;
                let mut info = trim(entry, &hull, &path)?;
                if let Some(height) = info["originAboveWaterM"].as_f64() {
                    info["equilibriumWorldY"] = json!(level + height);
                    info["initialOffsetM"] = json!(xyz[1] - level - height);
                }
                if info["canFloat"] == false {
                    alerts.push(format!("{name} exceeds sealed capacity and will submerge"))
                }
                hydro.push(info);
                let body = json!({"kind":"dynamic","mass":entry["massKg"],"canSleep":false,"buoyancy":0,"velocity":velocity,"terrain":false,
                       "shape":{"type":"box","halfExtents":entry["halfExtents"]}});
                entities.push(json!({"id":name,"at":at,"body":body,"components":{"Hull":hull}}));
                config.push(json!({"id":name,"center":xyz,"Body":body,"Extensions":{"ocean":{"Hull":hull}}}));
            }
        }
    }
    let mut calls = vec![json!({"tick":1,"method":"configure","args":sea})];
    let mut recent = Vec::<u64>::new();
    for (i, event) in list(v, "ripples", "source", 96)?.iter().enumerate() {
        let path = format!("ripples[{i}]");
        let tick = uint(&event["tick"], &format!("{path}.tick"), 1, u32::MAX as u64)?;
        if recent.last().is_some_and(|j| tick < *j) {
            return Err(format!("{path} precedes an earlier entry. Sort by tick"));
        }
        recent.retain(|&j| tick - j < 20);
        if recent.len() >= 8 {
            return Err(format!("{path} exceeds eight ripple events in 20 ticks"));
        }
        recent.push(tick);
        let mut data = event.clone();
        data.as_object_mut().unwrap().remove("tick");
        typed(&data, &fields["ripple"], &path, true)?;
        calls.push(json!({"tick":tick,"method":"ripple","args":data}));
    }
    if calls.len() > 1 && flags & 8 == 0 {
        alerts.push("Ripple events are muted by the source mask".into())
    }
    if !list(v, "rocks", "source", 8)?.is_empty() && flags & 256 == 0 {
        alerts.push("The source mask disables rock bathymetry".into())
    }
    let abbreviated = calls
        .iter()
        .filter(|c| c["tick"].as_u64().unwrap() <= 5)
        .cloned();
    let mut sample: Vec<_> = abbreviated.collect();
    sample.push(json!({"tick":5,"method":"sample","args":{"point":[0,level,0]}}));
    let plan = json!({"version":1,"calls":calls,"actors":config,
     "probe":{"id":"ocean","case":{"ticks":5,"seed":sea["seed"],"terrain":{"form":"flat","elevation":bottom,"water":"dry"},"calls":sample,"entities":entities}}});
    Ok(
        json!({"ok":true,"issues":[],"warnings":alerts,"enabled":active,"spectrum":spectrum,"hulls":hydro,"plan":plan}),
    )
}
pub fn handle(method: &str, args: &Value, files: &Files) -> Reply {
    if method == "describe" {
        check_keys(args, "args", &[])?;
        if !files.is_empty() {
            return Err("describe takes no files".into());
        }
        return Ok((
            json!({"id":"ocean","documents":notes(),"presets":presets(),"methods":serde_json::from_str::<Value>(include_str!("tools.json")).unwrap(),
     "fields":schema(),"example":preset("passage")?,"switchesByBitIndex":SWITCHES,
     "units":"SI metres, kilograms and seconds. Directions travel in XZ. Hull centers are world XYZ. Upright trim assumes no waves or acceleration. Distances in trim use local +X toward the bow. Per-column forces are reported for active columns in authored order.",
     "limits":{"hulls":4,"rocks":8,"ripplesPer20Ticks":8,"ripplesPerPlan":96,"patchMetres":128,"spacingM":0.5},
     "wind":"Optional weatherWind is the signed scene control in [-10, 10]. volumeVelocity is the local horizontal air sample. The effective wind includes the configured blend.",
     "execution":"Pass plan.probe to plugin.run. Apply plan.actors through project creation and plan.calls as ticked Psychoscript commands. The smoke case uses the first five ticks."}),
            vec![],
        ));
    }
    if !matches!(
        method,
        "create" | "edit" | "validate" | "spectrum" | "trim" | "compile"
    ) {
        return Err(format!("unknown method {method}"));
    }
    let mut keys = vec!["preset", "source", "weatherWind", "volumeVelocity"];
    if method == "edit" {
        keys.extend(["ops", "expected"])
    }
    check_keys(args, "args", &keys)?;
    let mut v = if let Some(q) = args.get("preset") {
        if !files.is_empty() || args.get("source").is_some() {
            return Err("choose one preset or source".into());
        }
        preset(q.as_str().ok_or("preset needs a string")?)?
    } else if method == "create" && files.is_empty() && args.get("source").is_none() {
        preset("lagoon")?
    } else {
        read(args, files)?
    };
    normalize(&mut v);
    if method == "edit" {
        v = patch(v, args)?
    }
    let mut report = match analyse(&v, args) {
        Ok(r) => r,
        Err(issue) if method == "validate" => {
            return Ok((json!({"ok":false,"issues":[issue]}), vec![]));
        }
        Err(issue) => return Err(issue),
    };
    let plan = report.as_object_mut().unwrap().remove("plan").unwrap();
    report["documentSha256"] = json!(digest(&v));
    let mut files = vec![];
    if matches!(method, "create" | "edit") {
        files.push(product("source", &v)?)
    }
    if matches!(method, "create" | "edit" | "compile") {
        files.push(product("plan", &plan)?)
    }
    Ok((report, files))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stock() {
        let f = Files::new();
        for k in presets().as_object().unwrap().keys() {
            assert!(handle("create", &json!({"preset":k}), &f).is_ok())
        }
        let (r, _) = handle("trim", &json!({"preset":"passage"}), &f).unwrap();
        assert!(r["hulls"][0]["canFloat"] == true);
        assert!(val(&r["hulls"][0]["originAboveWaterM"]).abs() < 0.01);
        assert_eq!(swell(&json!([-1, 0, 2, 24]))["bin"], json!([-8, 0]));
    }
    #[test]
    fn queue() {
        let mut v = preset("shore").unwrap();
        v["ripples"] = json!(vec![v["ripples"][0].clone(); 9]);
        assert!(analyse(&v, &json!({})).is_err());
        v["ripples"][8]["tick"] = json!(22);
        assert!(analyse(&v, &json!({})).is_ok());
    }
}
