//! Small metric patterns. Indices and groups follow the offline Cloth cooker.
use super::*;
use std::f64::consts::PI;

pub(super) struct Pattern {
    pub mesh: Value,
    pub fabric: Value,
    pub solver: Value,
    pub material: Value,
    pub attachments: Value,
}

fn overlay(base: &mut Value, doc: &Value, key: &str) -> ResultOf<()> {
    if let Some(changes) = doc.get(key) {
        for (k, v) in object(changes, key)? {
            base[k] = v.clone();
        }
    }
    Ok(())
}

fn controls(data: &Value, schema: &Value, label: &str) -> ResultOf<()> {
    for (k, v) in object(data, label)? {
        let path = format!("{label}.{k}");
        let rule = schema
            .get(k)
            .ok_or_else(|| format!("{path}: unsupported control"))?;
        let lo = rule["min"].as_f64().unwrap_or(-10000.);
        let hi = rule["max"].as_f64().unwrap_or(10000.);
        match rule["type"].as_str().unwrap_or("") {
            "bool" => {
                flag(v, &path)?;
            }
            "vec3" => {
                vecn::<3>(v, &path, lo, hi)?;
            }
            "quat" => {
                rotation(Some(v))?;
            }
            "entity" => {
                let n = rule["count"].as_u64().unwrap_or(1) as usize;
                for target in array(v, &path, n, n)? {
                    if !target.is_null() {
                        name(target, &path)?;
                    }
                }
            }
            "u32" => {
                uint(v, &path, lo.max(0.) as usize, hi as usize)?;
            }
            "f32" => {
                scalar(v, &path, lo, hi)?;
            }
            _ => return problem(&path, "unsupported field type"),
        }
    }
    Ok(())
}

pub(super) fn build(doc: &Value, contract: &Value) -> ResultOf<Pattern> {
    fields(
        doc,
        "source",
        &[
            "schema",
            "preset",
            "shape",
            "material",
            "fabric",
            "solver",
            "attachments",
            "rig",
            "mesh",
            "maps",
            "compact",
        ],
    )?;
    if doc["schema"] != 1 {
        return problem("schema", "expected Cloth document version 1");
    }
    let kind = name(&doc["preset"], "preset")?;
    let mut shape = json!({});
    overlay(&mut shape, doc, "shape")?;
    let mut solver = json!({});
    let (columns, rows, width, height, mut material, mut fabric) = match kind {
        "sheet" => (
            5,
            5,
            1.,
            1.,
            json!({"preset":"cotton"}),
            json!({"terrain":false,"climate":[0,0,0]}),
        ),
        "banner" => (
            3,
            4,
            1.15,
            1.6,
            json!({"preset":"linen"}),
            json!({"motif":1,"tint":[0.75,0.012,0.037],"trim":[0.96,0.62,0.18],"climate":[0,0,0],"wind":[1.25,0,2.5],"terrain":false}),
        ),
        "curtain" => (
            7,
            3,
            1.7,
            2.45,
            json!({"preset":"silk"}),
            json!({"tint":[0.18,0.15,0.54],"climate":[0,0,0.5]}),
        ),
        "cape" => {
            solver["continuous"] = json!(true);
            (
                6,
                6,
                0.78,
                1.82,
                json!({"preset":"wool","density":0.34,"thickness":0.058,"bend":0.18}),
                json!({"kind":1,"motif":1,"offset":[0,0.598,0.38],"collideOwner":true,
                     "terrain":false,"tint":[0.48,0.022,0.036],"trim":[0.94,0.58,0.16],"climate":[0,0,1.5]}),
            )
        }
        "sail" => (
            2,
            8,
            3.15,
            2.5,
            json!({"preset":"canvas","density":0.66,"damping":2.4,"bend":0.22}),
            json!({"kind":2,"motif":2,"tint":[0.85,0.72,0.49],"trim":[0.032,0.12,0.16],"climate":[0,0,1.5],"terrain":false}),
        ),
        "net" => {
            solver["continuous"] = json!(true);
            (
                5,
                5,
                1.,
                1.,
                json!({"preset":"elastic"}),
                json!({"climate":[0,0,0],"terrain":false}),
            )
        }
        "mesh" => (0, 0, 1., 1., json!({"preset":"cotton"}), json!({})),
        _ => {
            return problem(
                "preset",
                "choose sheet, banner, cape, curtain, net, sail or mesh",
            );
        }
    };
    let mut allowed = if kind == "mesh" {
        vec![]
    } else {
        vec!["width", "height"]
    };
    if !matches!(kind, "mesh" | "net") {
        allowed.extend(["columns", "rows"]);
    }
    match kind {
        "sail" => allowed.extend(["breakLoad", "duration", "camber", "tension"]),
        "curtain" => allowed.extend(["folds", "depth"]),
        "cape" => allowed.extend(["flare", "trail"]),
        _ => (),
    }
    fields(&shape, "shape", &allowed)?;
    let (mesh, mut attachments) = if kind == "mesh" {
        let data = doc
            .get("mesh")
            .ok_or("mesh: expected an indexed rest surface")?;
        (data.clone(), json!([]))
    } else {
        if doc.get("mesh").is_some() {
            return problem("mesh", "use preset mesh for an indexed source");
        }
        let u = integer(&shape, "columns", columns, 1, 47)?;
        let v = integer(&shape, "rows", rows, 1, 47)?;
        let w = numeric(&shape, "width", width, 0.08, 10.)?;
        let h = numeric(&shape, "height", height, 0.08, 10.)?;
        fabric["width"] = json!(w);
        fabric["height"] = json!(h);
        generate(kind, &shape, u, v, w, h)?
    };
    if let Some(list) = doc.get("attachments") {
        attachments = list.clone();
    }
    if doc["material"].get("preset").is_some() && doc["material"]["preset"] != material["preset"] {
        material = json!({});
    }
    overlay(&mut material, doc, "material")?;
    overlay(&mut solver, doc, "solver")?;
    if kind != "mesh"
        && ["width", "height"]
            .iter()
            .any(|k| doc["fabric"].get(*k).is_some())
    {
        return problem(
            "fabric",
            "set pattern dimensions in shape.width and shape.height",
        );
    }
    overlay(&mut fabric, doc, "fabric")?;
    controls(&solver, &contract["Surface"], "solver")?;
    controls(&fabric, &contract["Fabric"], "fabric")?;
    Ok(Pattern {
        mesh,
        fabric,
        solver,
        material,
        attachments,
    })
}

fn generate(
    kind: &str,
    shape: &Value,
    u: usize,
    v: usize,
    width: f64,
    height: f64,
) -> ResultOf<(Value, Value)> {
    let halves = if kind == "sail" { 2 } else { 1 };
    let n = (u + 1) * (v + 1) * halves;
    let tris = 2 * u * v * halves - usize::from(kind == "net") * 8;
    if n > 96 || tris > 160 {
        return problem(
            "shape",
            format!("requested {n} vertices and {tris} triangles, limits are 96 and 160"),
        );
    }
    let folds = integer(shape, "folds", 3, 1, 24)?;
    let depth = numeric(shape, "depth", 0.095, 0., 2.)?;
    let flare = numeric(shape, "flare", 0.71, 0., 6.)?;
    let trail = numeric(shape, "trail", 0.32, -2., 2.)?;
    let camber = numeric(shape, "camber", 0.14, -2., 2.)?;
    let mut positions = Vec::new();
    let mut ids = Vec::new();
    let mut uv = Vec::new();
    let mut faces = Vec::new();
    let mut panels = Vec::new();
    let mut top = Vec::new();
    let mut hem = Vec::new();
    for side in 0..halves {
        let prefix = if halves == 1 {
            ""
        } else if side == 0 {
            "p"
        } else {
            "s"
        };
        let panel = match (kind, side) {
            ("sail", 0) => "port",
            ("sail", _) => "starboard",
            ("net", _) => "net",
            _ => "panel",
        };
        for j in 0..=v {
            for i in 0..=u {
                let a = positions.len();
                let b = a + u + 1;
                let x = i as f64 / u as f64;
                let y = j as f64 / v as f64;
                let mut tex = [x, 1. - y];
                let p = match kind {
                    "sail" => {
                        let edge = 0.69 + 0.08 * (y * PI * 1.5).sin();
                        let sx = if side == 0 {
                            edge * x - 0.5
                        } else {
                            edge + (1. - edge) * x - 0.5
                        };
                        tex = [sx + 0.5, y];
                        [sx * width, -height * y, camber * (1. - 4. * sx * sx)]
                    }
                    "curtain" => [
                        (x - 0.5) * width,
                        -height * y,
                        depth * (x * 2. * folds as f64 * PI).sin(),
                    ],
                    "cape" => {
                        tex = [x, y];
                        [
                            (x - 0.5) * (width + flare * y),
                            -height * y + 0.057 * y * y * (3. * PI * x).sin(),
                            trail * y * y - 0.07 * (2. * x - 1.).powi(2)
                                + 0.047 * (5. * PI * x).sin(),
                        ]
                    }
                    "net" => {
                        let ticks = [0., 0.05, 0.45, 0.55, 0.95, 1.];
                        [width * (ticks[i] - 0.5), -height * ticks[j], 0.]
                    }
                    _ => [(x - 0.5) * width, -height * y, 0.],
                };
                let label = format!("{prefix}{i}_{j}");
                if j == 0 {
                    top.push(label.clone());
                }
                if j == v && i < u {
                    hem.push([label.clone(), format!("{prefix}{}_{j}", i + 1)]);
                }
                ids.push(label);
                positions.push(p);
                uv.push(tex);
                if i < u && j < v && !(kind == "net" && matches!(i, 1 | 3) && matches!(j, 1 | 3)) {
                    faces.extend([[a, b, a + 1], [a + 1, b, b + 1]]);
                    panels.extend([panel, panel]);
                }
            }
        }
    }
    let mut raw = json!({"positions":positions,"ids":ids,"uv":uv,"triangles":faces,
                       "panels":panels,"groups":{"rail":top},"edgeGroups":{"hem":hem}});
    let anchors = match kind {
        "sail" => {
            let chain = |p: &str| (0..=v).map(|i| format!("{p}_{i}")).collect::<Vec<_>>();
            let tension = numeric(shape, "tension", 0.018, 0., 1.)?;
            let load = numeric(shape, "breakLoad", 72., 0., 50000.)?;
            let duration = integer(shape, "duration", 3, 1, 65535)?;
            raw["groups"] =
                json!({"port":chain("p0"),"starboard":chain(&format!("s{u}")),"yard":top});
            raw["edgeGroups"] = json!({});
            raw["seams"] = json!([{"id":"curved","left":chain(&format!("p{u}")),"right":chain("s0"),
                                 "breakLoad":load,"duration":duration}]);
            json!([{"id":"yard","group":"yard","transfer":"script"},
                   {"id":"clewPort","vertices":[format!("p0_{v}")],"local":[-width/2.-tension,-height,0],"transfer":"script"},
                   {"id":"clewStarboard","vertices":[format!("s{u}_{v}")],"local":[width/2.+tension,-height,0],"transfer":"script"}])
        }
        "cape" => json!([{"id":"collar","vertices":&top[1..]},{"id":"clasp","vertices":[&top[0]]}]),
        _ => {
            let label = match kind {
                "net" => "rope",
                "banner" => "head",
                _ => "rail",
            };
            json!([{"id":label,"group":"rail"}])
        }
    };
    Ok((raw, anchors))
}
