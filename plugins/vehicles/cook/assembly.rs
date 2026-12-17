//! Convert validated source into components accepted by vehicleTools.bind.
use super::*;
fn channel(out: &mut Value, recipe: &Value, key: &str, mode: &str) -> R<()> {
    if key == "none" || key.is_empty() {
        return Ok(());
    }
    if let Some(prev) = out.get(key) {
        if prev["kind"] != mode {
            return Err(format!("channels/{key} has conflicting input ranges"));
        }
        return Ok(());
    }
    let range = if mode == "pedal" { [0, 1] } else { [-1, 1] };
    out[key] = json!({"owner":recipe["owner"],"neutral":0,"range":range,"hold":recipe["hold"],"kind":mode});
    Ok(())
}
fn pack(dst: &mut Value, rows: &[Value], defaults: Value, limit: usize) -> R<()> {
    if rows.len() > limit {
        return Err(format!("parts exceeds {limit} available slots"));
    }
    for (key, fill) in object(&defaults, "columns")? {
        let mut column: Vec<_> = rows.iter().map(|r| r[key].clone()).collect();
        column.resize(limit, fill.clone());
        dst[key] = Value::Array(column);
    }
    Ok(())
}
fn wheel(p: &Value, path: &str, pose: Pose, frac: f64) -> R<Value> {
    for (k, lo, hi) in [
        ("radius", 0.03, 4.),
        ("width", 0.01, 3.),
        ("rest", 0.02, 4.),
        ("travel", 0., n(p, "rest")),
        ("inertia", 0.01, 300.),
        ("spring", 0.01, 500000.),
        ("steer", -4., 4.),
    ] {
        within(p, path, k, lo, hi)?;
    }
    integer(&p["group"], &format!("{path}/group"), 0, 3)?;
    integer(&p["axle"], &format!("{path}/axle"), 0, 6)?;
    let axis = rotate(pose.q, unit(&p["axis"], path)?);
    if axis[1] >= -0.1 {
        return Err(format!("{path}/axis must face downward in body space"));
    }
    if pose.at.iter().any(|x| x.abs() > 40.) {
        return Err(format!("{path}/at exceeds 40 m in body space"));
    }
    let curve = vector::<4>(&p["curve"], &format!("{path}/curve"), 0., 10.)?;
    if curve[1] <= curve[0] || curve[2] > 1. {
        return Err(format!(
            "{path}/curve needs slide slip above peak and sliding grip at most 1"
        ));
    }
    Ok(json!({
      "mounts":[pose.at[0],pose.at[1],pose.at[2],p["radius"]],
      "struts":[p["rest"],p["travel"],p["spring"],p["bump"]],
      "rubber":[p["inertia"],p["grip"],p["longitudinal"],p["lateral"]],
      "roles":[p["steer"],frac,p["brake"],p["parking"]],
      "ids":p["id"],"widths":p["width"],"axes":axis,"groups":p["group"],
      "axle":p["axle"],"curve":curve,"driveScale":p["powerScale"]
    }))
}
fn module(parts: &Obj, p: &Value, path: &str, pose: Pose) -> R<Value> {
    let wet = p["medium"] == "water";
    if p.get("medium").is_some() && !wet && p["medium"] != "air" {
        return Err(format!("{path}/medium must be air or water"));
    }
    let foil = matches!(kind(p), "aerofoil" | "rudder");
    let code = match kind(p) {
        "aerofoil" | "rudder" => {
            if wet {
                5
            } else {
                2
            }
        }
        "thruster" => 1,
        "hover" => 6,
        _ => {
            if wet {
                4
            } else {
                3
            }
        }
    };
    if pose.at.iter().any(|x| x.abs() > 500.) {
        return Err(format!("{path}/at exceeds 500 m in body space"));
    }
    within(p, path, "radius", if wet { 0.001 } else { 0. }, 1e5)?;
    let mut row = json!({"kind":code,"ids":p["id"],"mounts":pose.at,
    "axes":rotate(pose.q,unit(&p["axis"],path)?),"up":rotate(pose.q,if p.get("up").is_some(){unit(&p["up"],path)?}else{XYZ[0]}),
    "lift":[0,0,0,0],"drag":[0,0,0,0]});
    if foil {
        within(p, path, "stall", 0.01, 0.78)?;
        within(p, path, "area", 0.001, 1e5)?;
        row["lift"] = json!(vector::<4>(&p["lift"], &format!("{path}/lift"), -8., 8.)?);
        row["drag"] = json!(vector::<4>(&p["drag"], &format!("{path}/drag"), 0., 10.)?);
        let mut wash = json!(0);
        if !p["washFrom"].is_null() && p["washFrom"] != "" {
            let other = text(&p["washFrom"], &format!("{path}/washFrom"))?;
            let prop = parts
                .get(other)
                .filter(|x| kind(x) == "propeller" && x["medium"] == p["medium"])
                .ok_or_else(|| {
                    format!("{path}/washFrom requires a propeller in the same medium")
                })?;
            wash = prop["id"].clone();
        }
        row["tuning"] = json!([p["area"], p["stall"], p["deflect"], p["incidence"]]);
        row["extra"] = json!([p["radius"], wash, p["induced"], p["rise"]]);
    } else if code == 6 {
        within(p, path, "clearance", 0.001, 1000.)?;
        within(p, path, "range", 0.001, 1e5)?;
        if n(p, "range") <= n(p, "clearance") {
            return Err(format!("{path}/range must exceed clearance"));
        }
        row["tuning"] = json!([p["clearance"], p["stiffness"], p["damping"], p["cap"]]);
        row["extra"] = json!([p["range"], p["radius"], 0, 0]);
    } else {
        within(p, path, "maxForceN", 0.001, 1e7)?;
        within(p, path, "reverse", 0., 1.)?;
        within(p, path, "steer", 0., 1.4)?;
        row["tuning"] = json!([p["maxForceN"], p["rise"], p["reverse"], p["steer"]]);
        row["extra"] = json!([p["freeSpeed"], p["rpm"], p["radius"], p["wash"]]);
    }
    Ok(row)
}
pub fn plan(c: &Value, doc: &Value) -> R<Value> {
    let recipe = resolve::expand(c, doc)?;
    let parts = object(&recipe["parts"], "parts")?;
    let poses = resolve::transforms(parts)?;
    let power = dynamics::route(&recipe, parts)?;
    let mut mounts = json!({});
    let mut wheels = Vec::new();
    let mut modules = Vec::new();
    for (key, p) in parts {
        let pose = poses[key];
        mounts[key] = json!({"at":pose.at,"rotation":pose.q,"id":p["id"],"visual":p["visual"]});
        if kind(p) == "wheel" {
            wheels.push(key.as_str());
        }
        if selected(kind(p)) {
            modules.push(key.as_str());
        }
    }
    wheels.sort_by(|a, b| {
        n(&parts[*a], "axle")
            .total_cmp(&n(&parts[*b], "axle"))
            .then_with(|| poses[*a].at[0].total_cmp(&poses[*b].at[0]))
    });
    let (count, slots) = (wheels.len(), modules.len());
    let probes = count + parts.values().filter(|v| kind(v) == "hover").count();
    let schema = &c["schema"];
    let cap = &schema["capacity"];
    let mut channels = json!({});
    let mut bindings = json!({});
    let mut ext = json!({});
    let mut rig = shown(
        &recipe,
        &[
            "owner",
            "hold",
            "sweep",
            "aero",
            "antiRoll",
            "rebound",
            "bumpStop",
            "steerLimit",
            "steerRate",
            "speedFade",
            "ackermann",
            "wetLoss",
            "brakeTorque",
            "parkTorque",
        ],
    );
    rig["count"] = json!(count);
    for (i, key) in ["abs", "traction", "stability"].iter().enumerate() {
        rig[*key] = recipe["aids"][i].clone();
    }
    if count > 0 {
        let mut rows = Vec::new();
        let mut seen = [0u32; 7];
        for (i, &id) in wheels.iter().enumerate() {
            let path = format!("parts/{id}");
            let p = &parts[id];
            rows.push(wheel(
                p,
                &path,
                poses[id],
                power.shares.get(id).copied().unwrap_or(0.),
            )?);
            let axle = n(p, "axle") as usize;
            seen[axle] += 1;
            if axle > 0 && seen[axle] > 2 {
                return Err(format!("{path}/axle may carry only two wheels"));
            }
            bindings[id] = json!({"id":p["id"],"wheel":true,"index":i,"owner":recipe["owner"]});
        }
        pack(
            &mut rig,
            &rows,
            json!({"mounts":[0,0,0,0.3],"struts":[0.3,0.2,10000,1000],
       "rubber":[1,1,10,10],"roles":[0,0,0,0]}),
            12,
        )?;
        ext["Ground"] = json!({});
        pack(
            &mut ext["Ground"],
            &rows,
            json!({"ids":0,"widths":0.2,"axes":[0,-1,0],"groups":0,
    "axle":0,"curve":[0.11,0.7,0.9,0.1],"driveScale":1}),
            12,
        )?;
        for (k, mode) in [("steer", "signed"), ("brake", "pedal"), ("park", "pedal")] {
            channel(&mut channels, &recipe, k, mode)?;
        }
        if power.driven.is_empty() {
            rig["motorTorque"] = json!(0);
            rig["powerKW"] = json!(0);
        }
    }
    if count > 0
        || ["normalArea", "aeroPoint", "wind"].iter().any(|&k| {
            recipe[k]
                .as_array()
                .is_some_and(|a| a.iter().any(|v| v.as_f64() != Some(0.)))
        })
    {
        ext["Ground"]["aeroPoint"] = recipe["aeroPoint"].clone();
        ext["Ground"]["normalArea"] = recipe["normalArea"].clone();
        ext["Ground"]["ambient"] = recipe["wind"].clone();
    }
    if let Some(motor) = power.motor.as_object() {
        for (k, x) in motor {
            rig[k] = x.clone();
        }
    }
    ext["Vehicle"] = rig;
    let explicit = !power.drive.is_null();
    if explicit {
        ext["Drive"] = power.drive;
    }
    if !power.driven.is_empty() {
        channel(
            &mut channels,
            &recipe,
            "throttle",
            if explicit { "pedal" } else { "signed" },
        )?;
    }
    if slots > 0 {
        let mut rows = Vec::new();
        for (i, &id) in modules.iter().enumerate() {
            let p = &parts[id];
            let row = module(parts, p, &format!("parts/{id}"), poses[id])?;
            let input = p["input"].as_str().unwrap_or("");
            let mode = if channels[input]["kind"] == "pedal" {
                "pedal"
            } else {
                "signed"
            };
            channel(&mut channels, &recipe, input, mode)?;
            channel(
                &mut channels,
                &recipe,
                p["vector"].as_str().unwrap_or(""),
                "signed",
            )?;
            bindings[id] = json!({"id":p["id"],"wheel":false,"index":i,"owner":p["owner"],"input":p["input"],
             "vector":p["vector"],"gain":p["gain"],"kind":row["kind"]});
            rows.push(row);
        }
        ext["Parts"] = shown(&recipe, &["hold", "owner", "wind"]);
        ext["Parts"]["count"] = json!(slots);
        pack(
            &mut ext["Parts"],
            &rows,
            json!({"kind":0,"ids":0,"mounts":ZERO,"axes":[0,0,-1],"up":[0,1,0],
       "tuning":[0,0,0,0],"extra":[0,0,0,0],"lift":[0,0,0,0],"drag":[0,0,0,0]}),
            12,
        )?;
    }
    let props = rigid::assemble(&recipe, parts, &poses, cap, &mut bindings, &mut ext)?;
    let keys = object(&ext, "components")?;
    let fuel = 22500 + count * 12500 + slots * 4200;
    let bytes = keys
        .keys()
        .map(|k| cap["bytes"][k].as_u64().unwrap_or(0))
        .sum::<u64>();
    let mut totals = budget(
        cap,
        [1, probes as u64, fuel as u64, bytes, keys.len() as u64],
    );
    let remaining = totals
        .as_object_mut()
        .and_then(|o| o.remove("remaining"))
        .ok_or("Budget lacks remaining fields")?;
    let preview = json!({"mass":props.mass,"center":props.center,"inertia":props.inertia,"offDiagonal":props.offdiag,"principal":props.principal,"inertiaOrientation":props.orientation,
  "releases":props.free.len(),"driven":power.driven,"probes":probes,"parts":slots,"wheels":count,
  "estimatedFuel":fuel,"capacity":cap,"units":schema["units"],"forward":[0,0,-1],"right":[1,0,0],
  "inputs":channels,"bytes":bytes,"mutable":schema["mutable"],"handling":recipe["handling"],"plan":totals});
    let actor = json!({"target":recipe["body"],"owner":recipe["owner"],"wheels":count,"parts":slots,"bindings":bindings,"explicit":explicit});
    Ok(
        json!({"ok":true,"recipe":recipe,"provenance":resolve::provenance(c,doc,&recipe)?,"preview":preview,"mounts":mounts,"actor":actor,
    "bindings":bindings,"body":props.body,"freeBodies":props.free,"components":ext,"channels":channels,
    "wheelOrder":wheels,"moduleOrder":modules,"remaining":remaining}),
    )
}
