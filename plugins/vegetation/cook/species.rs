//! The returned object is the fully resolved Psychoscript recipe, not an asset ID.
use super::*;

pub fn resolve(book: &Value, id: &str) -> ResultOf<Value> {
    let mut r = book["species"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == id)
        .ok_or_else(|| fail("preset", "unknown species or biome, see describe"))?
        .clone();
    let mut k = r["template"].as_str().map(str::to_owned);
    let mut seen = BTreeSet::new();
    while let Some(next) = k {
        ensure(seen.insert(next.clone()), "template", "inheritance cycle")?;
        let mut base = book["templates"]
            .get(&next)
            .ok_or_else(|| fail("template", "unknown template"))?
            .clone();
        k = base["extends"].as_str().map(str::to_owned);
        merge(&mut base, &r, 0)?;
        r = base;
    }
    Ok(r)
}
fn is_color(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
    })
}
fn validate(r: &Value, catalog: &Value) -> ResultOf<()> {
    fields(
        r,
        "source",
        "id version seed template extends form habitat trunk roots branches canopy leaves flowers bark wind growth motion collision budget grant variations ages",
    )?;
    key(&r["id"], "id")?;
    for k in ["template", "extends"] {
        if let Some(x) = r.get(k) {
            let name = key(x, k)?;
            ensure(
                catalog["templates"].get(name).is_some(),
                k,
                "unknown source template",
            )?
        }
    }
    ensure(r["version"] == 1, "version", "expected version 1")?;
    integer(&r["seed"], "seed", 0, u32::MAX as u64)?;
    ensure(
        matches!(
            key(&r["form"], "form")?,
            "tree"
                | "conifer"
                | "palm"
                | "shrub"
                | "grass"
                | "fern"
                | "flower"
                | "custom"
                | "debris"
        ),
        "form",
        "unrecognized growth form",
    )?;
    for h in array(&r["habitat"], "habitat", 1, 32)? {
        key(h, "habitat")?;
    }
    if let Some(x) = r.get("variations") {
        integer(x, "variations", 1, 4096)?;
    }
    if let Some(x) = r.get("ages") {
        for a in array(x, "ages", 1, 32)? {
            number(a, "ages", 0., 1.)?;
        }
    }
    ensure(
        r["collision"].is_boolean() && r.get("motion").is_none_or(Value::is_boolean),
        "collision",
        "motion and collision must be boolean",
    )?;
    // Never infer rights from the bytes of a caller's asset. These presets carry
    // their original geometry declaration. Binding any external surface is separate.
    ensure(
        r["grant"] == catalog["templates"]["broadleaf"]["grant"],
        "grant",
        "only the unchanged built-in geometry declaration is supported",
    )?;
    for (p, allowed) in [
        (
            "trunk",
            "count heightM radiusM taper curvature leanDeg forks youthHeight",
        ),
        ("roots", "count lengthM flare taper follow"),
        (
            "branches",
            "levels spacingM split angleDeg length width gravity light pruneBelow deflectDeg density",
        ),
        ("canopy", "radiusM shoulder top asymmetry"),
        (
            "leaves",
            "shape map sizeM density spread tiltDeg color variation emission",
        ),
        ("flowers", "density open sizeM color"),
        ("bark", "map scaleM color roughness"),
        ("wind", "stiffness damping phase degrees"),
        (
            "growth",
            "matureDays ageSize leafOn leafOff winterCover autumn",
        ),
        ("budget", "vertices branches cards joints coarse"),
    ] {
        fields(&r[p], p, allowed)?;
    }
    for (p, k, a, b) in [
        ("trunk", "count", 1, 128),
        ("trunk", "forks", 0, 128),
        ("roots", "count", 0, 64),
        ("branches", "levels", 0, 5),
        ("growth", "matureDays", 1, 365000),
        ("budget", "vertices", 1, 240000),
        ("budget", "branches", 0, 240000),
        ("budget", "cards", 0, 240000),
        ("budget", "joints", 3, 256),
        ("budget", "coarse", 1, 240000),
    ] {
        integer(&r[p][k], &format!("{p}.{k}"), a, b)?;
    }
    for (p, k, lo, hi) in [
        ("trunk", "heightM", 0.02, 120.),
        ("trunk", "radiusM", 0.001, 10.),
        ("trunk", "taper", 0., 1.),
        ("trunk", "curvature", 0., 2.),
        ("trunk", "leanDeg", -90., 90.),
        ("trunk", "youthHeight", 0., 1.),
        ("roots", "lengthM", 0., 500.),
        ("roots", "flare", 0.01, 10.),
        ("roots", "taper", 0., 1.),
        ("roots", "follow", 0., 1.),
        ("branches", "spacingM", 0.03, 100.),
        ("branches", "split", 0., 1.),
        ("branches", "gravity", -10., 10.),
        ("branches", "light", -10., 10.),
        ("branches", "pruneBelow", 0., 1.),
        ("branches", "deflectDeg", 0., 180.),
        ("branches", "density", 0., 10.),
        ("canopy", "radiusM", 0.01, 30.),
        ("canopy", "shoulder", 0., 1.),
        ("canopy", "top", 0., 2.),
        ("canopy", "asymmetry", 0., 2.),
        ("leaves", "density", 0., 80.),
        ("leaves", "spread", 0., 10.),
        ("leaves", "variation", 0., 1.),
        ("flowers", "density", 0., 1.),
        ("flowers", "sizeM", 0.0001, 10.),
        ("bark", "scaleM", 0.0001, 100.),
        ("bark", "roughness", 0., 1.),
        ("wind", "damping", 0., 1.),
        ("wind", "phase", -10., 10.),
        ("growth", "winterCover", 0., 1.),
    ] {
        number(&r[p][k], &format!("{p}.{k}"), lo, hi)?;
    }
    if let Some(x) = r["leaves"].get("emission") {
        number(x, "leaves.emission", 0., 100.)?;
    }
    for p in ["leaves", "flowers", "bark"] {
        ensure(
            is_color(&r[p]["color"]),
            &format!("{p}.color"),
            "expected #RRGGBB",
        )?;
    }
    for p in ["leaves", "bark"] {
        let Some(x) = r[p].get("map") else {
            return Err(fail(p, "missing material map or null"));
        };
        if !x.is_null() {
            key(x, &format!("{p}.map"))?;
        }
    }
    key(&r["leaves"]["shape"], "leaves.shape")?;
    pair(&r["leaves"]["sizeM"], "leaves.sizeM", 0.0001, 20.)?;
    pair(&r["leaves"]["tiltDeg"], "leaves.tiltDeg", -180., 180.)?;
    pair(&r["branches"]["angleDeg"], "branches.angleDeg", -180., 180.)?;
    vector(&r["branches"]["length"], "branches.length", 5, 0., 8.)?;
    vector(&r["branches"]["width"], "branches.width", 5, 0., 2.)?;
    vector(&r["wind"]["stiffness"], "wind.stiffness", 3, 0., 1.)?;
    vector(&r["wind"]["degrees"], "wind.degrees", 3, 0., 180.)?;
    let g = &r["growth"];
    ensure(is_color(&g["autumn"]), "growth.autumn", "expected #RRGGBB")?;
    let knots = vector(&g["ageSize"], "growth.ageSize", 5, 0., 1.)?;
    ensure(
        knots[1] >= 0.05 && knots.windows(2).all(|k| k[0] <= k[1]),
        "growth.ageSize",
        "expected five ascending growth knots, quarter size at least 0.05",
    )?;
    for (p, a) in [
        ("growth.leafOn", &g["leafOn"]),
        ("growth.leafOff", &g["leafOff"]),
        ("flowers.open", &r["flowers"]["open"]),
    ] {
        pair(a, p, 0., 364.)?;
        for x in a.as_array().unwrap() {
            integer(x, p, 0, 364)?;
        }
    }
    let [a, b] = pair(&g["leafOn"], "growth.leafOn", 0., 364.)?;
    let [c, d] = pair(&g["leafOff"], "growth.leafOff", 0., 364.)?;
    ensure(
        a < b && b <= c && c < d,
        "growth.leafOff",
        "leaf-on and leaf-off ramps must be nonempty and ordered",
    )
}
pub fn search(catalog: &Value, args: &Value) -> ResultOf<Vec<Value>> {
    let mut list = Vec::new();
    let [lo, hi] = if let Some(x) = args.get("heightM") {
        pair(x, "heightM", 0., 120.)?
    } else {
        [0., 120.]
    };
    for k in ["habitat", "form"] {
        if let Some(x) = args.get(k) {
            key(x, k)?;
        }
    }
    for entry in catalog["species"].as_array().unwrap() {
        let id = entry["id"].as_str().unwrap();
        let r = resolve(catalog, id)?;
        if args.get("form").is_some_and(|v| r["form"] != *v)
            || args
                .get("habitat")
                .is_some_and(|v| !r["habitat"].as_array().unwrap().contains(v))
            || !(lo..=hi).contains(&r["trunk"]["heightM"].as_f64().unwrap())
        {
            continue;
        }
        list.push(json!({"id":id,"form":r["form"],"heightM":r["trunk"]["heightM"],"habitat":r["habitat"]}));
    }
    Ok(list)
}
fn guild(r: &Value) -> u64 {
    if r["id"] == "reed" {
        4
    } else {
        match r["form"].as_str().unwrap() {
            "conifer" => 2,
            "flower" | "grass" | "fern" => 3,
            _ => 1,
        }
    }
}
fn traits(r: &Value, args: &Value) -> ResultOf<Value> {
    let slot = integer(args.get("slot").unwrap_or(&json!(1)), "slot", 1, 16)?;
    let id = integer(
        args.get("species").unwrap_or(&json!(100 + slot)),
        "species",
        5,
        u32::MAX as u64,
    )?;
    let class = integer(args.get("guild").unwrap_or(&json!(guild(r))), "guild", 1, 4)?;
    let g = &r["growth"];
    let color = g["autumn"].as_str().unwrap();
    let tint = (0..3)
        .map(|i| {
            let k = 1 + i * 2;
            (u8::from_str_radix(&color[k..k + 2], 16).unwrap() as f64 / 255.) * [3.4, 0.87, 0.6][i]
        })
        .collect::<Vec<_>>();
    let flowers = if r["flowers"]["density"].as_f64().unwrap() == 0. {
        json!([0, 0])
    } else {
        r["flowers"]["open"].clone()
    };
    Ok(
        json!({"slot":slot,"species":id,"guild":class,"matureDays":g["matureDays"],"heightM":r["trunk"]["heightM"],"radiusM":r["canopy"]["radiusM"],
 "winterCover":g["winterCover"],"leafOn":g["leafOn"],"leafOff":g["leafOff"],"flower":flowers,"sizeAtQuarters":&g["ageSize"].as_array().unwrap()[1..],
 "summerColor":[1,1,1],"fallColor":tint}),
    )
}
fn ease(x: f64) -> f64 {
    let t = x.clamp(0., 1.);
    t * t * (3. - 2. * t)
}
fn samples(r: &Value, args: &Value) -> ResultOf<Value> {
    let variant = integer(
        args.get("variant").unwrap_or(&json!(0)),
        "variant",
        0,
        u32::MAX as u64,
    )?;
    let health = number(args.get("health").unwrap_or(&json!(1)), "health", 0., 1.)?;
    let ages = args
        .get("ages")
        .cloned()
        .unwrap_or_else(|| json!([0.2, 0.5, 1]));
    let days = args
        .get("days")
        .cloned()
        .unwrap_or_else(|| json!([0, 91, 182, 273]));
    let ages = array(&ages, "ages", 1, 32)?;
    let days = array(&days, "days", 1, 32)?;
    let g = &r["growth"];
    let growth = vector(&g["ageSize"], "growth.ageSize", 5, 0., 1.)?;
    let id = format!("{}/{}/{}", r["id"].as_str().unwrap(), r["seed"], variant);
    let [a, b] = pair(&g["leafOn"], "growth.leafOn", 0., 364.)?;
    let [c, d] = pair(&g["leafOff"], "growth.leafOff", 0., 364.)?;
    let [open, close] = pair(&r["flowers"]["open"], "flowers.open", 0., 364.)?;
    let fade = ((close - open) * 0.16).max(1.);
    let winter = g["winterCover"].as_f64().unwrap();
    let mut seasonal = Vec::new();
    for v in days {
        let day = integer(v, "day", 0, 364)? as f64;
        let leaves = (winter
            + (1. - winter) * ease((day - a) / (b - a)) * (1. - ease((day - c) / (d - c))))
            * (0.44 + 0.56 * health);
        let bloom = if r["flowers"]["density"].as_f64().unwrap() == 0. {
            0.
        } else {
            leaves * ease((day - open) / fade) * ease((close - day) / fade)
        };
        seasonal.push(json!({"day":v,"leaves":leaves,"matureFlowering":bloom}));
    }
    let mut growth_rows = Vec::new();
    for v in ages {
        let age = number(v, "age", 0., 1.)?;
        let t = age * 4.;
        let k = (t.floor() as usize).min(3);
        let scale = growth[k] + (t - k as f64) * (growth[k + 1] - growth[k]);
        let mut stream = Stream::new(&format!("{id}/form"));
        let h = r["trunk"]["heightM"].as_f64().unwrap() * scale * stream.between(0.94, 1.06);
        let radius = r["trunk"]["radiusM"].as_f64().unwrap()
            * (0.035 + 0.965 * age.powf(1.23))
            * stream.between(0.93, 1.07);
        let crown = r["canopy"]["radiusM"].as_f64().unwrap() * scale * stream.between(0.93, 1.13);
        growth_rows.push(json!({"age":v,"scale":scale,"stemLengthM":h,"trunkRadiusM":radius,"crownRadiusM":crown,"floweringScale":(3.*age).min(1.)}));
    }
    Ok(
        json!({"specimen":id,"growth":growth_rows,"health":health,"season":seasonal,"units":"Seeded dimensions in metres before bending, pruning or age-dependent branch placement. Seasonal values assume fixed health. The guest uses 0.05 at birth, the authored curve uses growth.ageSize[0]."}),
    )
}
pub fn process(r: &Value, catalog: &Value, method: &str, args: &Value) -> Reply {
    validate(r, catalog)?;
    let maps: Vec<_> = ["bark", "leaves"]
        .iter()
        .filter_map(|k| r[*k]["map"].as_str())
        .collect();
    let mut report = json!({"kind":"species","id":r["id"],"form":r["form"],"seed":r["seed"],"heightM":r["trunk"]["heightM"],
   "maps":maps,"recommendedGuild":guild(r),"budget":r["budget"],"readyFor":"vegetation.generate","scope":"Recipe validity only. Run the project cook to check its site, mesh budget and source permissions."});
    let mut files = Vec::new();
    if method == "compile" {
        let command = traits(r, args)?;
        report["method"] = json!("species");
        report["plot"] = json!({"profile":command["slot"]});
        files.push(pack("profile", &command)?);
    }
    if method == "sample" {
        let samples = samples(r, args)?;
        report["specimen"] = samples["specimen"].clone();
        files.push(pack("samples", &samples)?);
    }
    Ok((report, files))
}
