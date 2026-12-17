//! Field curves, public request masks and advisory sound timing.
//! No simulation samples are fabricated for surface accumulation.
use super::*;
use std::collections::BTreeMap;

const REGION: &str = "density extinction wind coverage rain snow direct ambient hail gust turbulence scale period center radii shape rotation priority fade";
const CLOUD: &str = "center extent shape seed coverage density anvil erosion softness deformation drift shadow procedural layer";
const SURFACE: &str = "center radii rotation wetness standing snowCover shelter";

struct Curve<'a> {
    start: u64,
    end: u64,
    switch: Option<u64>,
    smooth: bool,
    a: Value,
    b: &'a Value,
}
impl Curve<'_> {
    fn at(&self, t: u64) -> Value {
        if let Some(tick) = self.switch {
            return if t < tick {
                self.a.clone()
            } else {
                self.b.clone()
            };
        }
        if t >= self.end {
            return self.b.clone();
        }
        if t <= self.start {
            return self.a.clone();
        }
        let x = (t - self.start) as f64 / (self.end - self.start) as f64;
        let u = if self.smooth {
            x * x * (3. - 2. * x)
        } else {
            x
        };
        let mix = |a: &Value, b: &Value| {
            let l = a.as_f64().unwrap();
            json!(l + (b.as_f64().unwrap() - l) * u)
        };
        if let (Some(a), Some(b)) = (self.a.as_array(), self.b.as_array()) {
            Value::Array(a.iter().zip(b).map(|(x, y)| mix(x, y)).collect())
        } else {
            mix(&self.a, self.b)
        }
    }
}
struct Director<'a> {
    data: &'a Value,
    keys: BTreeMap<(&'a str, &'a str), Vec<Curve<'a>>>,
}
impl<'a> Director<'a> {
    fn new(data: &'a Value) -> Self {
        let mut plan = Self {
            data,
            keys: BTreeMap::new(),
        };
        for track in data["tracks"].as_array().unwrap() {
            let section = track["section"].as_str().unwrap();
            let start = track["start"].as_u64().unwrap();
            let end = start + track["ticks"].as_u64().unwrap();
            for (key, target) in track["fields"].as_object().unwrap() {
                let discrete = key == "rotation"
                    || data["discrete"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|x| x == key);
                let stages = plan.keys.entry((section, key)).or_default();
                let from = stages
                    .last()
                    .map(|x| x.at(start))
                    .unwrap_or_else(|| data[section][key].clone());
                stages.push(Curve {
                    start,
                    end,
                    switch: if discrete {
                        track["switchTick"].as_u64()
                    } else {
                        None
                    },
                    smooth: track["ease"] == "smoothstep",
                    a: from,
                    b: target,
                });
            }
        }
        plan
    }
    fn apply(&self, values: &mut Value, t: u64) {
        for (&(section, key), stages) in &self.keys {
            if values.get(section).is_none() {
                continue;
            }
            let n = stages.partition_point(|v| v.start <= t);
            if n != 0 {
                values[section][key] = stages[n - 1].at(t)
            }
        }
    }
    fn frame(&self, t: u64) -> Check<Value> {
        let mut v = Value::Object(serde_json::Map::new());
        for (k, x) in self.data.as_object().unwrap() {
            if !matches!(k.as_str(), "tracks" | "discrete" | "strikes") {
                v[k] = x.clone()
            }
        }
        self.apply(&mut v, t);
        v["strikes"] = Value::Array(
            self.data["strikes"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["issue"] == t)
                .cloned()
                .collect(),
        );
        validate::together(&v)?;
        Ok(v)
    }
}
pub fn check_keyframes(data: &Value) -> Check<()> {
    let plan = Director::new(data);
    let mut times = BTreeSet::new();
    for (&(section, key), stages) in &plan.keys {
        if !matches!(
            (section, key),
            ("cloud" | "upper", "id") | ("region", "shape" | "fade" | "radii") | ("flow", "axis")
        ) {
            continue;
        }
        for s in stages {
            times.extend([s.start, s.end, (s.start + s.end) / 2]);
            if let Some(t) = s.switch {
                times.extend([t.saturating_sub(1), t]);
            }
        }
    }
    // Check dependent fields at breakpoints and every requested output tick.
    // The execution-time guest still validates every submitted command.
    let mut base = json!({"region":data["region"],"cloud":data["cloud"],"upper":data["upper"]});
    if let Some(flow) = data.get("flow") {
        base["flow"] = flow.clone()
    }
    for t in times {
        let mut v = base.clone();
        plan.apply(&mut v, t);
        validate::together(&v).map_err(|e| format!("{e} at tick {t}"))?;
    }
    Ok(())
}
fn equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| equal(x, y))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|q| equal(v, q)))
        }
        _ => a == b,
    }
}
fn command(list: &mut Vec<Value>, name: &str, args: Value) {
    list.push(json!({"name":name,"args":args}))
}
fn edit(list: &mut Vec<Value>, kind: &str, bits: &str, new: &Value, old: &Value) {
    let exists = !old.is_null() && old["active"] != false;
    if exists && (new["active"] == false || new["id"] != old["id"]) {
        command(list, &format!("remove{kind}"), json!({"id":old["id"]}));
    }
    if new["active"] == false {
        return;
    }
    let compare = exists && old["active"] == new["active"] && new["id"] == old["id"];
    let mut delta = json!({"id":new["id"]});
    let mut mask = 0u32;
    for (i, k) in bits.split_whitespace().enumerate() {
        if let Some(x) = new.get(k) {
            if compare && equal(&old[k], x) {
                continue;
            }
            mask |= 1 << i;
            delta[k] = x.clone()
        }
    }
    if mask != 0 {
        delta["mask"] = json!(mask);
        command(list, &format!("set{kind}"), delta)
    }
}
fn requests(now: &Value, old: &Value, listener: &Value, layers: u64) -> Vec<Value> {
    let mut list = Vec::new();
    if old.is_null() {
        let mut cfg = now["configure"].clone();
        cfg["layers"] = json!(layers);
        command(&mut list, "configure", cfg);
    }
    let region = &now["region"];
    let prior = &old["region"];
    edit(&mut list, "Region", REGION, region, prior);
    for (name, key) in [("setPrecip", "precip"), ("setFlow", "flow")] {
        if region["active"] == true
            && now.get(key).is_some()
            && (prior["active"] != true
                || prior["id"] != region["id"]
                || !equal(&now[key], &old[key]))
        {
            let mut patch = now[key].clone();
            patch["id"] = region["id"].clone();
            command(&mut list, name, patch);
        }
    }
    edit(&mut list, "Cloud", CLOUD, &now["cloud"], &old["cloud"]);
    if layers == 2 {
        edit(&mut list, "Cloud", CLOUD, &now["upper"], &old["upper"])
    }
    if old.is_null() {
        for k in ["open", "shed", "covered"] {
            edit(&mut list, "Surface", SURFACE, &now[k], &Value::Null)
        }
    }
    for event in now["strikes"].as_array().unwrap() {
        let mut payload = event.clone();
        payload.as_object_mut().unwrap().remove("issue");
        payload["listener"] = listener.clone();
        payload["speed"] = now["audio"]["speed"].clone();
        payload["cue"] = now["audio"]["code"].clone();
        command(&mut list, "strike", payload);
    }
    list
}
fn cue(event: &Value, audio: &Value, listener: &Value) -> Check<Value> {
    let point = xyz(&event["point"], "strike.point", -1e5, 1e5)?;
    let ear = xyz(listener, "listener", -1e5, 1e5)?;
    let d: [f64; 3] = std::array::from_fn(|i| point[i] - ear[i]);
    let distance = d.iter().map(|n| n * n).sum::<f64>().sqrt();
    let guest: [f32; 3] = std::array::from_fn(|i| point[i] as f32 - ear[i] as f32);
    let distance32 = guest.iter().map(|n| n * n).sum::<f32>().sqrt();
    let speed = audio["speed"].as_f64().unwrap();
    let issue = event["issue"].as_u64().unwrap();
    let start = event["startTick"].as_u64().unwrap_or(0).max(issue);
    let scheduled = start + (distance32 * 60. / speed as f32 + 0.5).floor() as u64;
    check(
        scheduled <= LAST,
        "listener",
        "guest thunder tick is outside the supported range",
    )?;
    let delay = (48000. * distance / speed).round() as u64;
    let precise = audio["timing"] == "sample";
    let due = if precise {
        start + delay / 800
    } else {
        scheduled
    };
    let offset = if precise { delay % 800 } else { 0 };
    check(
        due <= LAST,
        "audio",
        "sample delay is outside the supported range",
    )?;
    Ok(
        json!({"id":event["id"],"issue":issue,"startTick":start,"cue":audio["cue"],"timing":audio["timing"],
   "distanceM":distance,"speed":speed,"guestThunderTick":scheduled,"dueTick":due,"offsetSamples":offset,
   "lateIfConfirmedNextTick":due<=start,"inRange":distance<=audio["range"].as_f64().unwrap()}),
    )
}
pub fn run(
    method: &str,
    args: &Value,
    d: &Value,
    report: &mut Value,
) -> Check<(&'static str, Value)> {
    let director = Director::new(d);
    if method == "frames" {
        let mut items = Vec::new();
        for x in list(&args["ticks"], "ticks", 1, 16)? {
            let t = integer(x, "tick", 0, LAST)?;
            items.push(json!({"tick":t,"frame":director.frame(t)?}));
        }
        report["samples"] = json!(items.len());
        return Ok(("frames", json!({"rows":items})));
    }
    let listener = args.get("listener").unwrap_or(&d["point"]);
    xyz(listener, "listener", -1e5, 1e5)?;
    if method == "timeline" {
        let mut events = Vec::new();
        for event in d["strikes"].as_array().unwrap() {
            let issue = event["issue"].as_u64().unwrap();
            events.push(cue(event, &director.frame(issue)?["audio"], listener)?)
        }
        events.sort_by_key(|x| x["startTick"].as_u64().unwrap());
        report["advisory"] = json!(true);
        return Ok((
            "timeline",
            json!({"events":events,"listener":listener,"audioHz":48000,"tickHz":60,
       "confirmation":"Use weatherDirect or wait for guest events before emitting audio. A past dueTick is late and uses offset 0."}),
        ));
    }
    let start = integer(args.get("start").unwrap_or(&json!(1)), "start", 1, LAST)?;
    let count = integer(
        args.get("count").unwrap_or(&json!(1)),
        "count",
        1,
        64.min(LAST + 1 - start),
    )?;
    let layers = integer(
        args.get("layers").unwrap_or(&d["configure"]["layers"]),
        "layers",
        1,
        2,
    )?;
    let mut old = if start == 1 {
        Value::Null
    } else {
        director.frame(start - 1)?
    };
    let mut rows = Vec::new();
    let mut total = 0;
    for t in start..start + count {
        let now = director.frame(t)?;
        for event in now["strikes"].as_array().unwrap() {
            cue(event, &now["audio"], listener)?;
        }
        let commands = requests(&now, &old, listener, layers);
        total += commands.len();
        rows.push(json!({"tick":t,"commands":commands}));
        old = now;
    }
    report["requests"] = json!(total);
    report["requiresPriorTick"] = json!(start > 1);
    report["feedbackIncluded"] = json!(false);
    Ok((
        "commands",
        json!({"start":start,"count":count,"listener":listener,"layers":layers,"rows":rows}),
    ))
}
