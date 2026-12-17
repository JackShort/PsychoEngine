//! Validate the project library format and the subset of guest bounds used by it.
use super::*;
fn method(section: &str) -> Check<&'static str> {
    Ok(match section {
        "configure" => "configure",
        "region" => "setRegion",
        "precip" => "setPrecip",
        "flow" => "setFlow",
        "cloud" | "upper" => "setCloud",
        "open" | "shed" | "covered" => "setSurface",
        "strikes" => "strike",
        "audio" | "rates" => "",
        _ => return Err(fail(section, "unknown weather section")),
    })
}
pub fn description(section: &str, wire: &Value) -> Check<Value> {
    let m = method(section)?;
    let mut fields = match section {
        "audio" => {
            json!({"cue":{"type":"name"},"code":{"type":"u32","min":0,"max":LAST},"range":{"type":"f32","min":0.1,"max":10000},
       "gain":{"type":"f32","min":0,"max":4},"speed":wire["strike"]["speed"],"timing":{"enum":["tick","sample"]}})
        }
        "rates" => {
            json!({"rain":"per second","drying":"per second","ponding":"per second","runoff":"per second","snow":"per second","melt":"per second"})
        }
        _ => wire[m].clone(),
    };
    let row = fields.as_object_mut().unwrap();
    for k in ["mask", "clear"] {
        row.remove(k);
    }
    if section == "strikes" {
        for k in ["listener", "speed", "cue"] {
            row.remove(k);
        }
        row.insert(
            "issue".to_string(),
            json!({"type":"u32","min":1,"max":LAST}),
        );
    }
    if matches!(section, "cloud" | "upper" | "region") {
        row.insert("active".to_string(), json!({"type":"bool"}));
    }
    if let Some(v) = row.get_mut("id") {
        v["min"] = json!(1);
    }
    for k in ["radius", "radii", "extent"] {
        if let Some(v) = row.get_mut(k) {
            v["min"] = json!(0.001);
        }
    }
    Ok(fields)
}
fn required(section: &str) -> &'static str {
    match section {
        "configure" => "center span resolution fade lanes windAxis effects flashGain layers seed",
        "region" => "id active center radii shape fade",
        "cloud" | "upper" => "id center extent layer",
        "flow" => "axis radius radial swirl falloff",
        "precip" => "size speed response impact splash",
        "rates" => "rain drying ponding runoff snow melt",
        "audio" => "cue code range gain speed timing",
        "strikes" => "id issue point",
        _ => "id center radii",
    }
}
fn wire_value(path: &str, v: &Value, spec: &Value) -> Check<()> {
    let kind = spec["type"].as_str().unwrap_or_default();
    let min = spec["min"].as_f64().unwrap_or(0.);
    let max = spec["max"].as_f64().unwrap_or(0.);
    match kind {
        "u32" => {
            integer(v, path, min as u64, max as u64)?;
        }
        "i32" => {
            check(
                v.as_i64()
                    .is_some_and(|n| (min as i64..=max as i64).contains(&n)),
                path,
                "integer out of range",
            )?;
        }
        "f32" => {
            number(v, path, min, max)?;
        }
        "vec3" => {
            xyz(v, path, min, max)?;
        }
        "bool" => check(v.is_boolean(), path, "expected a boolean")?,
        "quat" => {
            let mut n = 0.;
            for a in list(v, path, 4, 4)? {
                n += number(a, path, -1., 1.)?.powi(2);
            }
            check(
                (n - 1.).abs() <= 1e-4,
                path,
                "use a normalized XYZW quaternion",
            )?
        }
        _ => return Err(fail(path, "unknown field type")),
    }
    Ok(())
}
fn value(section: &str, k: &str, v: &Value, wire: &Value) -> Check<()> {
    let path = format!("{section}.{k}");
    match (section, k) {
        ("audio", "timing") => check(
            matches!(v.as_str(), Some("tick" | "sample")),
            &path,
            "expected tick or sample",
        )?,
        ("audio", "cue") => short(v, &path)?,
        ("audio", "range") => {
            number(v, &path, 0.1, 10000.)?;
        }
        ("audio", "speed") => {
            number(v, &path, 1., 10000.)?;
        }
        ("audio", "gain") => {
            number(v, &path, 0., 4.)?;
        }
        ("audio", "code") => {
            integer(v, &path, 0, LAST)?;
        }
        ("rates", "rain" | "drying" | "ponding" | "runoff" | "snow" | "melt") => {
            number(v, &path, 0., 1e4)?;
        }
        ("strikes", "issue") => {
            integer(v, &path, 1, LAST)?;
        }
        ("strikes", "speed" | "cue" | "listener") | (_, "mask" | "clear") => {
            return Err(fail(&path, "managed by the director"));
        }
        ("region" | "cloud" | "upper", "active") => {
            check(v.is_boolean(), &path, "expected a boolean")?
        }
        _ => {
            let rule = wire[method(section)?]
                .get(k)
                .ok_or_else(|| fail(&path, "unknown field"))?;
            wire_value(&path, v, rule)?;
            if k == "id" {
                integer(v, &path, 1, LAST)?;
            }
            if matches!(k, "radii" | "extent") {
                xyz(v, &path, 0.001, 1e5)?;
            }
            if k == "radius" {
                number(v, &path, 0.001, 1e5)?;
            }
        }
    }
    Ok(())
}
fn section(name: &str, data: &Value, wire: &Value) -> Check<()> {
    let object = obj(data, name)?;
    for k in required(name).split_whitespace() {
        check(
            object.contains_key(k),
            &format!("{name}.{k}"),
            "missing required value",
        )?;
    }
    for (k, v) in object {
        value(name, k, v, wire)?;
    }
    Ok(())
}
fn axis(v: &Value, path: &str) -> Check<()> {
    let x = xyz(v, path, -1., 1.)?;
    check(
        x.iter().map(|n| n * n).sum::<f64>() > 1e-10,
        path,
        "axis must be nonzero",
    )
}
pub fn together(data: &Value) -> Check<()> {
    let region = &data["region"];
    let radii = xyz(&region["radii"], "region.radii", 0.001, 100000.)?;
    let limit = if region["shape"].as_u64() == Some(2) {
        radii[0]
    } else {
        radii.into_iter().fold(f64::INFINITY, f64::min)
    };
    check(
        region["fade"].as_f64().unwrap() <= limit,
        "region.fade",
        "fade exceeds the smallest active radius",
    )?;
    check(
        data["cloud"]["id"] != data["upper"]["id"],
        "upper.id",
        "cloud IDs must differ",
    )?;
    if let Some(v) = data.get("flow") {
        axis(&v["axis"], "flow.axis")?
    }
    Ok(())
}
fn grid(cfg: &Value) -> Check<u64> {
    let span = xyz(&cfg["span"], "configure.span", 0.01, 2e5)?;
    let center = xyz(&cfg["center"], "configure.center", -1e5, 1e5)?;
    let mut total = 1;
    for i in 0..3 {
        let n = integer(&cfg["resolution"][i], "configure.resolution", 1, 8)?;
        total *= n;
        // Check in f32 as well. At the edge of the host's extent a narrow range
        // that passes in f64 can collapse when the guest decodes it.
        let c = center[i] as f32;
        let h = span[i] as f32 * 0.5;
        let (lo, hi) = (c - h, c + h);
        check(
            lo >= -1e5 && hi <= 1e5 && hi - lo >= 0.01,
            "configure.span",
            "outside field limits or too narrow at guest precision",
        )?;
        let fade = cfg["fade"].as_f64().unwrap() as f32;
        check(
            fade <= h.min((hi - lo) * 0.5),
            "configure.fade",
            "must fit half the shortest span",
        )?;
    }
    check(total <= 256, "configure.resolution", "more than 256 cells")?;
    if cfg["lanes"].as_u64().unwrap() & 4 != 0 {
        axis(&cfg["windAxis"], "configure.windAxis")?
    }
    Ok(total)
}
fn tracks(d: &Value, wire: &Value) -> Check<()> {
    let discrete = list(&d["discrete"], "discrete", 1, 32)?;
    for k in discrete {
        short(k, "discrete")?;
    }
    for name in [
        "id",
        "active",
        "shape",
        "seed",
        "procedural",
        "layer",
        "priority",
        "shelter",
        "cue",
        "code",
        "timing",
    ] {
        check(
            discrete.iter().any(|x| x == name),
            "discrete",
            &format!("missing field {name}"),
        )?;
    }
    let mut previous = 0;
    let mut count = 0;
    for (i, track) in list(&d["tracks"], "tracks", 0, 64)?.iter().enumerate() {
        let p = format!("tracks[{i}]");
        fields(track, &p, "section start ticks ease fields switchTick")?;
        let s = track["section"].as_str().unwrap_or_default();
        check(
            matches!(
                s,
                "cloud" | "upper" | "region" | "precip" | "flow" | "rates" | "audio"
            ) && d.get(s).is_some(),
            &p,
            "section cannot be tracked or is missing",
        )?;
        let start = integer(&track["start"], &format!("{p}.start"), previous, LAST)?;
        let duration = integer(&track["ticks"], &format!("{p}.ticks"), 0, LAST - start)?;
        let end = start + duration;
        check(
            if duration == 0 {
                track["ease"] == "cut"
            } else {
                matches!(track["ease"].as_str(), Some("linear" | "smoothstep"))
            },
            &p,
            "use a zero-duration cut or positive linear or smoothstep ramp",
        )?;
        previous = start;
        if let Some(t) = track.get("switchTick") {
            integer(t, &format!("{p}.switchTick"), start, end)?;
        }
        let values = obj(&track["fields"], &p)?;
        count += values.len();
        check(
            !values.is_empty() && count <= 256,
            &p,
            "require at least one field, up to 256 across all tracks",
        )?;
        for (k, target) in values {
            let original = d[s]
                .get(k)
                .ok_or_else(|| fail(&format!("{p}.{k}"), "missing base value"))?;
            value(s, k, target, wire)?;
            if discrete.iter().any(|x| x == k) || k == "rotation" {
                check(
                    track.get("switchTick").is_some(),
                    &format!("{p}.switchTick"),
                    "required for a discrete field",
                )?;
            } else {
                check(
                    original.is_number() && target.is_number()
                        || original.is_array() && target.is_array(),
                    &p,
                    "continuous fields must be numeric",
                )?;
            }
        }
    }
    Ok(())
}
pub fn source_deck(d: &Value, wire: &Value) -> Check<u64> {
    fields(
        d,
        "source",
        "schema version name point configure region cloud upper precip flow open shed covered rates audio strikes discrete tracks",
    )?;
    check(d["schema"] == 1, "schema", "expected 1")?;
    integer(&d["version"], "version", 1, LAST)?;
    short(&d["name"], "name")?;
    xyz(&d["point"], "point", -1e5, 1e5)?;
    for s in [
        "configure",
        "region",
        "cloud",
        "upper",
        "precip",
        "open",
        "shed",
        "covered",
        "rates",
        "audio",
    ] {
        section(s, &d[s], wire)?;
    }
    if let Some(flow) = d.get("flow") {
        section("flow", flow, wire)?;
    }
    let cells = grid(&d["configure"])?;
    check(
        d["open"]["id"] != d["shed"]["id"]
            && d["open"]["id"] != d["covered"]["id"]
            && d["covered"]["id"] != d["shed"]["id"],
        "surface.id",
        "IDs must be distinct",
    )?;
    let mut seen = BTreeSet::new();
    for e in list(&d["strikes"], "strikes", 0, 8)? {
        section("strikes", e, wire)?;
        if e["lightLumens"].as_f64().unwrap_or(0.) > 0. {
            xyz(&e["point"], "strikes.point", -10000., 10000.)?;
        }
        check(
            seen.insert(e["id"].as_u64().unwrap()),
            "strikes.id",
            "duplicate strike",
        )?;
        let at = e["startTick"].as_u64().unwrap_or(0);
        check(
            at == 0 || at >= e["issue"].as_u64().unwrap(),
            "strikes.startTick",
            "strike starts before issue",
        )?;
    }
    together(d)?;
    tracks(d, wire)?;
    direction::check_keyframes(d)?;
    Ok(cells)
}
