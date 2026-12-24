//! Plan and compile a cut solid with independently publishable mesh parts.
//! World scripts reuse the same controller, support graph and transaction API.
use super::*;
use fracture::{Cell, Partition};
use geometry::{add, cross, dot, inverse, scale, sub, turn};
use solid::{Corner, area, centroid, norm, unit};

pub fn preset() -> Value {
    json!({"version":1,"id":"tablet","material":"stone","rest":[0,1.55,0],"anchors":["part00"],
        "pattern":{"type":"planes","planes":[
         {"normal":[1,0.24,0.3],"point":[-0.34,0,0]},
         {"normal":[1,-0.24,0.02],"point":[0.35,0,0]}]},
        "surfaces":{"outside":{"color":"#af9d80","roughness":0.61},
             "inside":{"color":"#653524","roughness":0.92}},
        "interior":"inside","textureSize":512,"texelsPerMetre":384})
}

fn source(args: &Value, files: &Files) -> Result<Value> {
    check_keys(args, &["source", "expected", "ops"], "args")?;
    let mut query = args.clone();
    if files.is_empty() && query.get("source").is_none() {
        query["source"] = preset();
    }
    let method = if query.get("ops").is_some() {
        "edit"
    } else {
        "create"
    };
    let doc = author::request(method, &query, files)?;
    check_keys(
        &doc,
        &[
            "version",
            "id",
            "material",
            "properties",
            "mesh",
            "sourceAsset",
            "anchors",
            "groups",
            "pattern",
            "rest",
            "velocity",
            "spin",
            "motion",
            "body",
            "free",
            "support",
            "poolLimit",
            "clusters",
            "split",
            "active",
            "rate",
            "impulseScale",
            "impactRadius",
            "impactFloor",
            "cosmeticPieces",
            "effects",
            "interior",
            "surfaces",
            "textureSize",
            "texelsPerMetre",
            "minVolume",
            "collision",
        ],
        "solid",
    )?;
    require(doc["version"] == 1, "Expected solid version 1")?;
    if let Some(asset) = doc.get("sourceAsset") {
        check_keys(
            asset,
            &[
                "id",
                "digest",
                "pin",
                "meshId",
                "pieces",
                "lod",
                "author",
                "license",
                "distribute",
            ],
            "sourceAsset",
        )?;
        require(
            doc.get("mesh").is_some(),
            "A referenced source requires its fitted mesh",
        )?;
        for key in ["id", "author", "license"] {
            let value = asset[key].as_str().unwrap_or("");
            require(
                !value.trim().is_empty() && value.len() <= 512,
                "Expected the original source ID, author and licence",
            )?;
        }
        for key in ["digest", "meshId", "pin"] {
            let value = asset[key].as_str().unwrap_or("");
            require(
                value.len() == 64
                    && value
                        .bytes()
                        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
                &format!("Expected the lowercase source {key} from models.mesh"),
            )?;
        }
        require(
            matches!(asset["lod"].as_str(), Some("fine" | "coarse")),
            "Select fine or coarse",
        )?;
        let mut prior = None;
        for index in array(&asset["pieces"], "sourceAsset.pieces", 1, 256)? {
            let current = index
                .as_u64()
                .filter(|v| *v < MAX_PARTS as u64)
                .ok_or("Invalid source piece")?;
            require(
                prior.map_or(true, |last| last < current),
                "List unique source pieces in ascending order",
            )?;
            prior = Some(current);
        }
        require(
            asset["distribute"].is_boolean(),
            "Set distribute for the derived model",
        )?;
    }
    Ok(doc)
}

fn classification(doc: &Value) -> Value {
    if let Some(meta) = doc.get("sourceAsset") {
        json!({"kind":"model","asset":meta})
    } else if doc.get("mesh").is_some() {
        json!({"kind":"unverified","author":"Project source","license":"Permission not provided","distribute":false})
    } else {
        json!({"kind":"generated","author":"Project author","license":"Original project geometry","distribute":true})
    }
}

fn author_assembly(doc: &Value, pieces: &[Cell], joins: &[Value]) -> Result<recipe::Assembly> {
    let mut source = json!({"version":1,"id":doc["id"],"automatic":false,"joins":joins});
    for field in [
        "anchors",
        "properties",
        "groups",
        "material",
        "free",
        "support",
        "poolLimit",
        "clusters",
        "split",
        "active",
        "rate",
        "rest",
        "velocity",
        "spin",
        "motion",
        "body",
        "impulseScale",
        "impactRadius",
        "impactFloor",
        "cosmeticPieces",
        "effects",
    ] {
        if let Some(value) = doc.get(field) {
            source[field] = value.clone()
        }
    }
    let mut shapes = BTreeMap::new();
    let mut labels = vec![];
    for p in pieces {
        let spec = json!({"id":p.name,"centre":p.shape.centre,"size":p.shape.size});
        labels.push(spec);
        shapes.insert(p.name.clone(), p.shape.clone());
    }
    source["pieces"] = Value::Array(labels);
    recipe::with_solids(&source, &shapes)
}

#[derive(Default)]
struct Stream {
    corners: BTreeMap<([u64; 8], [i64; 3]), usize>,
    points: Vec<V>,
    normals: Vec<V>,
    uv: Vec<[f64; 2]>,
    indices: Vec<usize>,
    tangents: Vec<V>,
    from: Vec<(Option<usize>, i32)>,
}
impl Stream {
    fn triangle(&mut self, tri: [Corner; 3], origin: V, face: &solid::Face) -> Result<()> {
        let d = sub(tri[1].p, tri[0].p);
        let e = sub(tri[2].p, tri[0].p);
        let geom = unit(cross(d, e))?;
        require(
            dot(geom, area(&face.ring)) > 0.,
            "A surface triangle reversed during clipping",
        )?;
        let du = |k: usize| tri[k].uv[0] - tri[0].uv[0];
        let dv = |k: usize| tri[k].uv[1] - tri[0].uv[1];
        let det = du(1) * dv(2) - dv(1) * du(2);
        let t = if det.abs() > 1e-12 {
            scale(sub(scale(d, dv(2)), scale(e, dv(1))), 1. / det)
        } else {
            solid::basis(geom)?.0
        };
        for v in tri {
            let ortho = sub(t, scale(v.normal, dot(t, v.normal)));
            let tangent = if norm(ortho) > 1e-12 {
                unit(ortho)?
            } else {
                solid::basis(v.normal)?.0
            };
            // Share complete corners, never just positions. A UV seam,
            // creased normal or tangent discontinuity keeps a separate index.
            let point = sub(v.p, origin);
            let full = [
                point[0],
                point[1],
                point[2],
                v.normal[0],
                v.normal[1],
                v.normal[2],
                v.uv[0],
                v.uv[1],
            ];
            let key = (
                full.map(f64::to_bits),
                tangent.map(|x| (x * 1e12).round() as i64),
            );
            let next = self.points.len();
            let index = *self.corners.entry(key).or_insert(next);
            self.indices.push(index);
            if index != next {
                continue;
            }
            self.points.push(point);
            self.normals.push(v.normal);
            self.tangents.push(tangent);
            self.uv.push(v.uv);
        }
        self.from.push((face.source, face.section));
        Ok(())
    }
    fn insert(&mut self, f: &solid::Face, origin: V) -> Result<()> {
        let r = &f.ring;
        if r.len() == 3 {
            return self.triangle([r[0], r[1], r[2]], origin, f);
        }
        // A fan about the average corner preserves even collinear edge splits.
        let mut avg = Corner {
            p: ZERO,
            normal: ZERO,
            uv: [0., 0.],
        };
        for v in r {
            avg.p = add(avg.p, v.p);
            avg.normal = add(avg.normal, v.normal);
            for i in 0..2 {
                avg.uv[i] += v.uv[i]
            }
        }
        let inv = 1. / r.len() as f64;
        avg.p = scale(avg.p, inv);
        avg.uv = avg.uv.map(|u| u * inv);
        avg.normal = unit(avg.normal)?;
        for i in 0..r.len() {
            self.triangle([avg, r[i], r[(i + 1) % r.len()]], origin, f)?
        }
        Ok(())
    }
}

fn style(source: &Value, key: &str, inside: bool) -> Result<Value> {
    let base = source.get("surfaces").and_then(|x| x.get(key));
    let defaults = json!({});
    let s = base.unwrap_or(&defaults);
    check_keys(s, &["color", "metallic", "roughness", "surface"], "surface")?;
    let color = if let Some(value) = s.get("color") {
        value.as_str().ok_or("Set a #rrggbb color")?
    } else if inside {
        "#625041"
    } else {
        "#bdb093"
    };
    require(
        color.len() == 7
            && color.starts_with('#')
            && color[1..].bytes().all(|ch| ch.is_ascii_hexdigit()),
        "Set a #rrggbb color",
    )?;
    let mut output = json!({"color":color,"roughness":field(s,"roughness",0.,1.,if inside{0.9}else{0.58})?,
                "metallic":field(s,"metallic",0.,1.,0.)?});
    if let Some(v) = s.get("surface") {
        output["surface"] = json!(id(v, "surface")?);
    }
    Ok(output)
}

fn streams(doc: &Value, cells: &[Cell], source: &str, out: &mut package::Outcome) -> Result<Value> {
    let mut models = json!({});
    let mut parts: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut materials = BTreeSet::new();
    let mut triangles = 0;
    let grants = classification(doc);
    for cell in cells {
        let mut batches: BTreeMap<(bool, &str), Stream> = BTreeMap::new();
        for face in &cell.faces {
            let k = (face.section != 0, face.material.as_str());
            materials.insert(k.1);
            batches
                .entry(k)
                .or_default()
                .insert(face, cell.shape.centre)?;
        }
        let mut refs = vec![];
        for ((inside, key), stream) in batches {
            let appearance = style(doc, key, inside)?;
            let num = stream.indices.len() / 3;
            triangles += num;
            let mut settings = json!({"triangles":num,"coarseTriangles":num,"mergeStatic":false,"clustered":false});
            if let Some(asset) = appearance.get("surface") {
                settings["surface"] = asset.clone();
            }
            let request = json!({"geometry":{"kind":"mesh","positions":stream.points,"normals":stream.normals,
              "indices":stream.indices,"uv":stream.uv,"metallic":appearance["metallic"],"roughness":appearance["roughness"],
              "color":appearance["color"]},"settings":settings});
            let hash = digest(&json!([request, grants, key, inside, stream.from]));
            let name = format!("cut-{}", &hash[..26]);
            if models.get(&name).is_none() {
                models[&name] = json!({"request":request,"triangles":num,"slot":key,"inside":inside,
                               "hash":hash,"tangents":stream.tangents,"faces":stream.from});
            }
            refs.push(name);
        }
        parts.insert(cell.name.clone(), refs);
    }
    let most = (cells.len() * 3).max(96);
    require(
        models.as_object().unwrap().len() <= most,
        &format!("Use at most {most} distinct piece surfaces"),
    )?;
    let most = (cells.len() * 2048).max(65_536);
    require(
        triangles <= most,
        &format!("Generated mesh exceeds {most} triangles. Reduce cuts or simplify the input"),
    )?;
    if let Some(slots) = doc.get("surfaces") {
        for key in slots
            .as_object()
            .ok_or("Expected a map of surfaces")?
            .keys()
        {
            require(
                materials.contains(key.as_str()),
                &format!("Unused material slot {key}"),
            )?;
        }
    }
    let mut rendered = 0usize;
    for (key, pubrow) in out.binding["publication"].as_object().unwrap().clone() {
        let pivot = vector(&pubrow["pivot"], "pivot", -20000., 20000.)?;
        let q = inverse(std::array::from_fn(|i| {
            pubrow["rotation"][i].as_f64().unwrap()
        }));
        let labels = pubrow["parts"].as_array().unwrap();
        let mut visuals = vec![];
        for label in labels {
            let n = label.as_str().unwrap();
            let c = cells
                .iter()
                .find(|cell| cell.name == n)
                .unwrap()
                .shape
                .centre;
            let offset = turn(q, sub(c, pivot));
            for model in &parts[n] {
                visuals
                    .push(json!({"kind":"model","asset":model,"rotation":q,"translation":offset}));
            }
        }
        if out.binding["actors"][&key]["visible"] == true {
            rendered += visuals.len()
        }
        out.binding["actors"][&key]["visual"] = json!({"kind":"group","parts":visuals});
    }
    let data = json!({"version":1,"source":source,"models":models,"rights":grants,"pieces":parts});
    require(
        bytes(&data).len() <= (cells.len() * 128 * 1024).max(64 * 1024 * 1024),
        "Split the solid into smaller source regions",
    )?;
    let key = digest(&data);
    out.binding["modelHash"] = json!(key);
    out.report["modelHash"] = json!(key);
    out.report["surfaceAssets"] = json!(models.as_object().unwrap().len());
    out.report["visiblePlacements"] = json!(rendered);
    out.report["estimatedTriangles"] = json!(triangles);
    Ok(data)
}

pub fn cook(method: &str, args: &Value, files: &Files) -> Reply {
    let doc = source(args, files)?;
    let hash = digest(&doc);
    let mut products = vec![product("source", &doc)];
    let default = solid::stone();
    let mesh = doc.get("mesh").unwrap_or(&default);
    let density = field(&doc, "texelsPerMetre", 0.01, 16384., 512.)?;
    let texels = uint(&doc, "textureSize", 1, 16384, 1024)?;
    let repeat = density / texels as f64;
    let (shell, eps) = solid::read(mesh, repeat)?;
    let props = solid::inspect(&shell, eps, true)?;
    let min_volume = field(&doc, "minVolume", 0., 1e6, 1e-9)?;
    let inside = doc
        .get("interior")
        .or_else(|| doc["properties"].get("interior"))
        .map(|v| id(v, "interior"))
        .transpose()?
        .unwrap_or_else(|| "inside".into());
    require(
        shell.iter().all(|face| face.material != inside),
        "Assign a distinct interior slot",
    )?;
    let operation = Partition {
        eps,
        repeat,
        inside,
        min_volume,
    };
    let cells = operation.fracture(&shell, &props, &doc["pattern"])?;
    let joins = fracture::interfaces(&cells, eps)?;
    let a = author_assembly(&doc, &cells, &joins)?;
    let layout = graph::layout(&a, &[])?;
    let mode = doc.get("collision").map_or(Ok("auto"), |v| {
        v.as_str().ok_or("Expected a collision policy")
    })?;
    let plan = hull::Plan::new(&a, &layout, mode)?;
    let mut package = package::compile_with_plan(&a, &layout, &hash, Some(&plan))?;
    let hulls = plan.summarize(&mut package)?;
    let models = streams(&doc, &cells, &hash, &mut package)?;
    let mut report = package.report;
    let material = &a.parts[0];
    report["response"] = json!({"material":material.profile,"values":material.physics,"origin":material.origin,
        "interior":operation.inside,
        "interiorOrigin":if doc.get("interior").is_some(){"interior"}else if doc["properties"].get("interior").is_some(){"properties.interior"}else{"inside"}});
    report["shape"] = json!({"vertices":props.vertices.len(),"sourceFaces":shell.len(),
         "sourceVolumeM3":props.volume,"relativeError":(report["volumeM3"].as_f64().unwrap()-props.volume).abs()/props.volume,
         "centre":props.centre,"inertiaPerKg":props.inertia,"textureRepeatPerMetre":repeat,
         "provenance":models["rights"],"pattern":doc["pattern"]["type"]});
    let fragments = cells
        .iter()
        .map(|cell| {
            json!({"id":cell.name,"vertices":cell.shape.vertices.len(),"volume":cell.shape.volume,
         "centre":cell.shape.centre,"inertiaPerKg":cell.shape.inertia,
         "inside":cell.faces.iter().filter(|f|f.section!=0).map(|f|json!({
              "section":f.section,"area":norm(area(&f.ring)),"centre":centroid(&f.ring)
         })).collect::<Vec<_>>()})
        })
        .collect::<Vec<_>>();
    let geometry = json!({"source":hash,"pieces":fragments,"interfaces":joins,"hulls":hulls,"bodies":package.binding["publication"]});
    products.push(product("geometry", &geometry));
    if method == "compileSolid" {
        products.push(product("surfaces", &models));
        products.push(product("binding", &package.binding));
        products.push(product("probe", &package.case));
    }
    Ok((report, products))
}
