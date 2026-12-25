//! Run a recipe and read what it said into a [`Doc`].
//!
//! A recipe is Psychoscript with no clock, no unseeded randomness and no host
//! access. `prelude.psy` only writes down each call with its line. Every
//! check is here, from one table for each function.
use crate::{
    doc::*,
    fault::{Fault, Result, nearest},
};
use psychoscript::{
    Clock, Diagnostic, DiagnosticKind, HostFunction, HostValue, Limits, ProgramOptions, Runtime,
    providers::{DisabledClock, DisabledRandom},
};
use serde_json::{Map, Value, json};
use std::sync::{Arc, Mutex};

const PRELUDE: &str = include_str!("prelude.psy");
pub const MAX_SOURCE: usize = 64 * 1024;
const TIMEOUT_MS: u64 = 5_000;
const MARK: char = '\u{1}';

/// A finished run.
#[derive(Clone, Debug)]
pub struct Run {
    pub doc: Doc,
    /// The recipe's own values by name.
    pub params: Map<String, Value>,
    pub logs: Vec<String>,
}

/// `given` overrides the values that the recipe declares with `params`.
pub fn run(source: &str, given: &Map<String, Value>) -> Result<Run> {
    if source.len() > MAX_SOURCE {
        return Err(Fault::new("recipe_too_long", format!("The recipe has {} bytes. It may have {MAX_SOURCE}.", source.len())));
    }
    let names = "params, random, sphere, box, capsule, ring, cone, model, fluid, gas, burning, look, source, burst, collider, ground, wind, push, vortex, attract, drag, shock, turbulence, breakup, detail, repeat";
    let before = format!("const __kit = (function (host) {{\n{PRELUDE}\nreturn {{ api, said }}\n}})(__host)\nconst {{ {names} }} = __kit.api\n;(function (__kit, __host) {{\n");
    let first = before.lines().count() as u32;
    let last = first + source.lines().count().max(1) as u32;
    let limits = Limits {
        max_steps: Some(10_000_000),
        max_heap_bytes: Some(64 << 20),
        timeout_ms: Some(TIMEOUT_MS),
        clock: Clock::ThreadCpu,
        max_source_bytes: Some(MAX_SOURCE * 3),
        max_result_bytes: Some(8 << 20),
        max_output_bytes: Some(16 << 10),
        ..Limits::default()
    };
    let declared = Arc::new(Mutex::new(Map::new()));
    let (own, values) = (declared.clone(), Value::Object(given.clone()));
    let outcome = Runtime::make()
        .clock(DisabledClock::new("Recipes have no clock"))
        .random(DisabledRandom::new("Recipes have no unseeded randomness. Use random(seed), which returns a function"))
        .program_lines(first + 1, last)
        .limits(limits)
        .globals(move |_| [("__host", host(first, own.clone(), values.clone()))])
        .execute_with(format!("{before}{source}\n}})()\nreturn __kit.said").as_str(), &ProgramOptions::new().typescript(true));
    let logs = outcome.log_lines();
    let said = outcome.json().map_err(|e| explain(&e, source, first))?;
    let params = std::mem::take(&mut *declared.lock().unwrap_or_else(|e| e.into_inner()));
    let known: Vec<&str> = params.keys().map(String::as_str).collect();
    if let Some(name) = given.keys().find(|k| !params.contains_key(*k)) {
        let fault = Fault::new("unknown_param", format!("The recipe has no parameter `{name}`. It has {}.", if known.is_empty() { "none".into() } else { known.join(", ") }));
        return Err(match nearest(name, &known) {
            Some(best) => fault.fix(format!("params: {{ \"{best}\": … }}")),
            None => fault.fix("Declare it with params({ … }) at the top of the recipe."),
        });
    }
    Ok(Run { doc: read(&said)?, params, logs })
}

/// The same with cells `scale` times as large, for a quick look or a fine
/// one. Cells never grow past the thinnest source.
pub fn scaled(source: &str, given: &Map<String, Value>, scale: f32) -> Result<Run> {
    let mut made = run(source, given)?;
    let thin = made.doc.sources.iter().map(|s| thin(&s.body.shape)).fold(f32::MAX, f32::min);
    made.doc.cell = (made.doc.cell * scale).min(made.doc.cell.max(thin / THIN));
    Ok(made)
}

fn host(first: u32, declared: Arc<Mutex<Map<String, Value>>>, given: Value) -> HostValue {
    let here = HostFunction::new(move |_, call| match call.location() {
        Some(at) if at.0 > first => HostValue::from_json(&json!(at.0 - first)),
        _ => HostValue::Null,
    });
    let declare = HostFunction::new(move |args, _| {
        if let Some(Value::Object(v)) = args.first().and_then(HostValue::to_json) {
            *declared.lock().unwrap_or_else(|e| e.into_inner()) = v;
        }
        HostValue::Undefined
    });
    HostValue::object([
        ("here", here.into()),
        ("declare", declare.into()),
        ("given", HostFunction::new(move |_, _| HostValue::from_json(&given)).into()),
    ])
}

fn explain(e: &Diagnostic, source: &str, first: u32) -> Box<Fault> {
    let text = e.message_lossy();
    let head = text.lines().next().unwrap_or_default();
    if let Some(at) = head.find(MARK)
        && let Ok(v) = serde_json::from_str::<Value>(&head[at + 1..])
    {
        let field = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
        return Fault::new(&field("code"), field("message")).fix(field("fix")).line(v["line"].as_u64().map(|l| l as u32));
    }
    let line = e.location.and_then(|l| l.0.checked_sub(first)).filter(|&l| l > 0 && l as usize <= source.lines().count().max(1));
    let shown = line.and_then(|l| source.lines().nth(l as usize - 1)).unwrap_or_default().trim();
    let shown: String = shown.chars().take(100).collect();
    match e.kind {
        DiagnosticKind::TimeoutExceeded | DiagnosticKind::SliceExceeded | DiagnosticKind::StepExceeded => Fault::new("too_slow", "The recipe ran on without an end.").fix("Look for a loop that never stops."),
        _ => {
            let shown = if shown.is_empty() { String::new() } else { format!(", in: {shown}") };
            Fault::new("recipe_failed", format!("{}{shown}", head.trim_end_matches('.'))).fix("guide \"fluid api\" lists every function.")
        }
    }
    .line(line)
}

/// One call with its options, each of which must be asked for.
struct Call<'a> {
    name: String,
    line: Option<u32>,
    all: &'a Map<String, Value>,
    asked: Vec<&'static str>,
}
impl<'a> Call<'a> {
    fn bad(&self, key: &str, want: &str, got: &Value) -> Box<Fault> {
        let got: String = got.to_string().chars().take(60).collect();
        Fault::new("bad_value", format!("{}() {key} needs {want}, not {got}.", self.name)).line(self.line)
    }
    fn get(&mut self, key: &'static str) -> Option<&'a Value> {
        self.asked.push(key);
        self.all.get(key)
    }
    fn some(&mut self, key: &'static str, least: f32, most: f32) -> Result<Option<f32>> {
        let Some(v) = self.get(key) else { return Ok(None) };
        let want = format!("a number from {least} to {most}");
        match v.as_f64().map(|x| x as f32) {
            Some(x) if (least..=most).contains(&x) => Ok(Some(x)),
            Some(x) => Err(self.bad(key, &want, v).fix(format!("{key}: {}", x.clamp(least, most)))),
            None => Err(self.bad(key, &want, v)),
        }
    }
    fn num(&mut self, key: &'static str, into: &mut f32, least: f32, most: f32) -> Result<()> {
        if let Some(x) = self.some(key, least, most)? {
            *into = x;
        }
        Ok(())
    }
    fn triple(&self, key: &str, v: &Value) -> Result<V3> {
        let list: Option<Vec<f32>> = v.as_array().map(|l| l.iter().filter_map(|x| x.as_f64().map(|x| x as f32)).collect());
        match list.as_deref() {
            Some(&[x, y, z]) if v.as_array().unwrap().len() == 3 && [x, y, z].iter().all(|x| x.abs() <= 100_000.) => Ok([x, y, z]),
            _ => Err(self.bad(key, "three numbers [x, y, z]", v)),
        }
    }
    fn vec(&mut self, key: &'static str, into: &mut V3) -> Result<()> {
        if let Some(v) = self.get(key) {
            *into = self.triple(key, v)?;
        }
        Ok(())
    }
    fn end(&self) -> Result<()> {
        match self.all.keys().find(|k| !self.asked.contains(&k.as_str())) {
            None => Ok(()),
            Some(k) => {
                let fault = Fault::new("unknown_option", format!("{}() has no option `{k}`. It takes {}.", self.name, self.asked.join(", "))).line(self.line);
                Err(match nearest(k, &self.asked) {
                    Some(best) => fault.fix(best),
                    None => fault,
                })
            }
        }
    }
    fn body(&mut self) -> Result<Body> {
        let Some(v) = self.get("shape") else {
            return Err(Fault::new("no_shape", format!("{}() needs a shape.", self.name)).fix("sphere(0.2).at(0, 0.1, 0)").line(self.line));
        };
        let Some(all) = v.as_object().filter(|o| o.contains_key("kind")) else {
            return Err(self.bad("shape", "a shape such as sphere(0.2)", v));
        };
        let kind = all["kind"].as_str().unwrap_or_default().to_owned();
        let mut c = Call { name: kind.clone(), line: all["line"].as_u64().map(|l| l as u32).or(self.line), all, asked: vec!["kind", "line"] };
        let size = |c: &mut Call, key, other: Option<f32>, least: f32| match (c.some(key, least, 1000.)?, other) {
            (Some(x), _) | (None, Some(x)) => Ok(x),
            _ => Err(Fault::new("missing_size", format!("{}() needs {key} in metres.", c.name)).line(c.line)),
        };
        const LEAST: f32 = 0.001;
        let shape = match kind.as_str() {
            "sphere" => Shape::Sphere { radius: size(&mut c, "radius", None, LEAST)? },
            "box" => {
                let x = size(&mut c, "x", None, LEAST)?;
                Shape::Box { size: [x, size(&mut c, "y", Some(x), LEAST)?, size(&mut c, "z", Some(x), LEAST)?] }
            }
            "capsule" => Shape::Capsule { radius: size(&mut c, "radius", None, LEAST)?, height: size(&mut c, "height", None, 0.)? },
            "ring" => Shape::Ring { radius: size(&mut c, "radius", None, LEAST)?, thick: size(&mut c, "thick", None, LEAST)? },
            "model" => {
                let Some(name) = c.get("id").and_then(Value::as_str).filter(|n| !n.is_empty()) else {
                    return Err(Fault::new("no_model", "model() needs the id of a model of the project.").fix("model(\"log\")").line(c.line));
                };
                let mut m = Model { name: name.into(), parts: vec![], scale: [1.; 3], clip: None, pace: 1., once: false, hollow: false, layer: None, file: String::new(), low: [0.; 3], high: [0.; 3], solid: None };
                match c.get("scale") {
                    None => {}
                    Some(v) if v.is_array() => m.scale = c.triple("scale", v)?,
                    Some(_) => m.scale = [c.some("scale", 0.001, 1000.)?.unwrap_or(1.); 3],
                }
                if m.scale.iter().any(|x| *x <= 0.) {
                    return Err(c.bad("scale", "numbers above 0", &json!(m.scale)));
                }
                if let Some(v) = c.get("parts") {
                    let list: Option<Vec<String>> = v.as_array().and_then(|l| l.iter().map(|x| x.as_str().map(str::to_owned)).collect());
                    m.parts = list.filter(|l| !l.is_empty()).ok_or_else(|| c.bad("parts", "a list of names", v))?;
                }
                if let Some(v) = c.get("clip") {
                    m.clip = Some(v.as_str().ok_or_else(|| c.bad("clip", "the name of a clip", v))?.to_owned());
                }
                c.num("pace", &mut m.pace, 0.01, 100.)?;
                (m.once, m.hollow) = (c.yes("once")?, c.yes("hollow")?);
                m.layer = c.some("layer", 0.0001, 100.)?;
                Shape::Model(Box::new(m))
            }
            _ => Shape::Cone { radius: size(&mut c, "radius", None, 0.)?, top: size(&mut c, "top", None, 0.)?, height: size(&mut c, "height", None, LEAST)? },
        };
        let mut body = Body { shape, at: [0.; 3], turn: [0.; 3], path: vec![] };
        c.vec("at", &mut body.at)?;
        c.vec("turn", &mut body.turn)?;
        if let Some(v) = c.get("path") {
            let want = "a list of [seconds, [x, y, z]] in order of time";
            for row in v.as_array().ok_or_else(|| c.bad("path", want, v))? {
                let time = row[0].as_f64().ok_or_else(|| c.bad("path", want, row))? as f32;
                if body.path.last().is_some_and(|k: &Key| k.time >= time) {
                    return Err(c.bad("path", want, v));
                }
                body.path.push(Key { time, at: c.triple("path", &row[1])? });
            }
        }
        c.end()?;
        Ok(body)
    }
    fn name(&mut self, used: &[&str]) -> Result<String> {
        let what = self.name.clone();
        let v = self.get("name").unwrap_or(&Value::Null);
        let Some(name) = v.as_str().filter(|n| !n.is_empty() && n.len() <= 64) else {
            return Err(Fault::new("no_name", format!("{what}() needs a name first.")).fix(format!("{what}(\"fire\", sphere(0.2), {{ … }})")).line(self.line));
        };
        if used.contains(&name) {
            return Err(Fault::new("name_twice", format!("There are two of `{name}`.")).fix("Give each source and collider a name of its own.").line(self.line));
        }
        Ok(name.to_owned())
    }
    fn yes(&mut self, key: &'static str) -> Result<bool> {
        match self.get(key) {
            None => Ok(false),
            Some(Value::Bool(b)) => Ok(*b),
            Some(v) => Err(self.bad(key, "true or false", v)),
        }
    }
    fn color(&mut self, key: &'static str, into: &mut V3) -> Result<()> {
        let Some(v) = self.get(key) else { return Ok(()) };
        let hex = v.as_str().and_then(|s| s.strip_prefix('#')).filter(|s| s.len() == 6).and_then(|s| u32::from_str_radix(s, 16).ok());
        let Some(hex) = hex else { return Err(self.bad(key, "a color such as \"#8a8a90\"", v)) };
        *into = [16, 8, 0].map(|k| {
            let c = (hex >> k & 255) as f32 / 255.;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        });
        Ok(())
    }
    /// `start` and `stop`, or `seconds` instead of `stop`. What says neither
    /// is there from the beginning, also in the run-up.
    fn span(&mut self, from: f32) -> Result<(f32, Option<f32>)> {
        let mut start = from;
        self.num("start", &mut start, -1000., 1000.)?;
        let stop = self.some("stop", -1000., 1000.)?;
        let seconds = self.some("seconds", 0.001, 1000.)?;
        Ok((start, stop.or(seconds.map(|s| start.max(0.) + s))))
    }
}

fn thin(shape: &Shape) -> f32 {
    match *shape {
        Shape::Sphere { radius } | Shape::Capsule { radius, .. } => radius * 2.,
        Shape::Box { size } => size.into_iter().fold(f32::MAX, f32::min),
        Shape::Ring { thick, .. } => thick * 2.,
        Shape::Cone { radius, top, height } => (radius.max(top) * 2.).min(height),
        // It gives off gas in a layer that is never thinner than the cells.
        Shape::Model(_) => f32::MAX,
    }
}
/// A source as thin as this many cells is the least that works.
const THIN: f32 = 1.;
const ALWAYS: f32 = -1000.;

fn read(said: &Value) -> Result<Doc> {
    let mut doc = Doc::default();
    let mut once: Vec<&str> = vec![];
    let mut lines = vec![];
    let mut warmed = false;
    let rows = said.as_array().map(Vec::as_slice).unwrap_or_default();
    for row in rows {
        let name = row["fn"].as_str().unwrap_or_default();
        let empty = Map::new();
        let mut c = Call { name: name.into(), line: row["line"].as_u64().map(|l| l as u32), all: row["all"].as_object().unwrap_or(&empty), asked: vec![] };
        const MANY: [&str; 8] = ["source", "burst", "collider", "push", "vortex", "attract", "drag", "shock"];
        if once.contains(&name) && !MANY.contains(&name) {
            return Err(Fault::new("said_twice", format!("{name}() may be called once.")).fix("Put every option into one call.").line(c.line));
        }
        once.push(name);
        let used: Vec<String> = doc.sources.iter().map(|s| s.name.clone()).chain(doc.colliders.iter().map(|s| s.name.clone())).collect();
        let used: Vec<&str> = used.iter().map(String::as_str).collect();
        match name {
            "fluid" => {
                c.num("cell", &mut doc.cell, 0.001, 10.)?;
                c.num("seconds", &mut doc.seconds, 0.04, 120.)?;
                c.num("fps", &mut doc.fps, 1., 120.)?;
                if let Some(x) = c.some("warm", 0., 120.)? {
                    (doc.warm, warmed) = (x, true);
                }
                c.num("air", &mut doc.air, 150., 400.)?;
                let mut seed = doc.seed as f32;
                c.num("seed", &mut seed, 0., 1e6)?;
                doc.seed = seed as u32;
                doc.memory = c.some("memory", 64., 1048576.)?.map(|m| m as u32);
            }
            "gas" => {
                let g = &mut doc.gas;
                c.num("lift", &mut g.lift, -10., 10.)?;
                c.num("weight", &mut g.weight, -10., 10.)?;
                c.num("fade", &mut g.fade, 0., 100.)?;
                c.num("cool", &mut g.cool, 0., 100.)?;
                c.num("swirl", &mut g.swirl, 0., 50.)?;
                c.num("drag", &mut g.drag, 0., 100.)?;
                c.num("clear", &mut g.clear, 0., 100.)?;
            }
            "burning" => {
                let b = &mut doc.burning;
                c.num("rate", &mut b.rate, 0., 1000.)?;
                c.num("ignition", &mut b.ignition, 0., 3000.)?;
                c.num("heat", &mut b.heat, 0., 6000.)?;
                c.num("soot", &mut b.soot, 0., 50.)?;
                c.num("expand", &mut b.expand, 0., 50.)?;
                c.num("flame", &mut b.flame, 0.01, 10.)?;
                c.num("glow", &mut b.glow, 0., 100_000.)?;
                c.num("smother", &mut b.smother, 0., 1.)?;
            }
            "look" => {
                let l = &mut doc.look;
                c.color("smoke", &mut l.smoke)?;
                c.num("density", &mut l.density, 0., 10_000.)?;
                c.num("glow", &mut l.glow, 0., 1000.)?;
                c.num("warmer", &mut l.warmer, -2000., 6000.)?;
                c.num("exposure", &mut l.exposure, 0.01, 100.)?;
                if let Some(v) = c.get("stage") {
                    l.stage = Some(serde_json::from_value(v.clone()).map_err(|_| c.bad("stage", "\"day\", \"dusk\" or \"night\"", v))?);
                }
            }
            "source" | "burst" => {
                let burst = name == "burst";
                let mut s = Source {
                    name: c.name(&used)?,
                    body: c.body()?,
                    smoke: 0.,
                    heat: 0.,
                    fuel: 0.,
                    add: c.yes("add")?,
                    velocity: [0.; 3],
                    spread: 0.,
                    pressure: 0.,
                    start: 0.,
                    stop: None,
                    rough: 0.3,
                    grain: 0.,
                    flicker: 3.,
                };
                c.num("smoke", &mut s.smoke, 0., 1000.)?;
                c.num("fuel", &mut s.fuel, 0., 1000.)?;
                let heat = c.some("heat", -300., 6000.)?;
                // Fuel without a spark would only drift.
                s.heat = heat.unwrap_or(if s.fuel > 0. { 1200. } else { 0. });
                c.vec("velocity", &mut s.velocity)?;
                c.num("spread", &mut s.spread, -1000., 1000.)?;
                c.num("pressure", &mut s.pressure, -1000., 1000.)?;
                c.num("rough", &mut s.rough, 0., 1.)?;
                c.num("flicker", &mut s.flicker, 0., 100.)?;
                // How large a model is shows only later.
                s.grain = c.some("grain", 0.001, 1000.)?.unwrap_or(if matches!(s.body.shape, Shape::Model(_)) { 0. } else { s.body.shape.reach() * 0.6 });
                (s.start, s.stop) = c.span(if burst { 0. } else { ALWAYS })?;
                if burst && s.stop.is_none() {
                    s.stop = Some(s.start + 0.12);
                }
                c.end()?;
                if s.stop.is_some_and(|t| t <= s.start) {
                    return Err(Fault::new("stops_first", format!("`{}` stops before it starts.", s.name)).fix("stop: later than start").line(c.line));
                }
                if s.smoke == 0. && s.fuel == 0. && s.heat == 0. {
                    return Err(Fault::new("empty_source", format!("`{}` gives off nothing.", s.name)).fix("smoke: 1, or fuel: 1 for fire").line(c.line));
                }
                lines.push((s.name.clone(), c.line));
                doc.sources.push(s);
            }
            "collider" => {
                let one = Collider { name: c.name(&used)?, body: c.body()? };
                doc.colliders.push(one);
            }
            "ground" => {
                let mut y = 0.;
                c.num("y", &mut y, -10_000., 10_000.)?;
                doc.ground = Some(y);
            }
            "wind" => c.vec("velocity", &mut doc.wind)?,
            "turbulence" | "breakup" => {
                let n = if name == "breakup" { &mut doc.breakup } else { &mut doc.turbulence };
                n.strength = if name == "breakup" { 6. } else { 2. };
                c.num("strength", &mut n.strength, 0., 1000.)?;
                c.num("scale", &mut n.scale, 0.002, 1000.)?;
                c.num("speed", &mut n.speed, 0., 100.)?;
                c.num("settle", &mut n.settle, 0., 1000.)?;
            }
            "detail" => {
                let mut d = Detail { size: 0., depth: 0.5, rough: 0.5, crisp: 0.5, licks: 0.5, cracks: 0. };
                c.num("size", &mut d.size, 0.001, 1000.)?;
                c.num("depth", &mut d.depth, 0., 2.)?;
                c.num("rough", &mut d.rough, 0., 1.)?;
                c.num("crisp", &mut d.crisp, 0., 1.)?;
                c.num("licks", &mut d.licks, 0., 1.)?;
                c.num("cracks", &mut d.cracks, 0., 1.)?;
                doc.detail = Some(d);
            }
            "repeat" => {
                let mut r = Repeat { seconds: 2., blend: 0. };
                c.num("seconds", &mut r.seconds, 0.1, 60.)?;
                r.blend = r.seconds * 0.4;
                c.num("blend", &mut r.blend, 0.04, 60.)?;
                if r.blend > r.seconds {
                    return Err(Fault::new("bad_value", "repeat() blend is longer than the loop.").fix(format!("blend: {}", r.seconds * 0.4)).line(c.line));
                }
                doc.repeat = Some(r);
            }
            _ => {
                let kind = match name {
                    "vortex" => ForceKind::Vortex,
                    "attract" => ForceKind::Attract,
                    "drag" => ForceKind::Drag,
                    "shock" => ForceKind::Shock,
                    _ => ForceKind::Push,
                };
                let mut f = Force { kind, at: [0.; 3], axis: [0., 1., 0.], strength: 5., radius: 1., start: 0., stop: None, speed: 20. };
                c.vec("at", &mut f.at)?;
                c.vec("axis", &mut f.axis)?;
                c.num("strength", &mut f.strength, -10_000., 10_000.)?;
                c.num("radius", &mut f.radius, 0.001, 10_000.)?;
                c.num("speed", &mut f.speed, 0.01, 10_000.)?;
                (f.start, f.stop) = c.span(if kind == ForceKind::Shock { 0. } else { ALWAYS })?;
                if f.axis == [0.; 3] {
                    return Err(c.bad("axis", "a direction", &json!(f.axis)).fix("axis: [0, 1, 0]"));
                }
                doc.forces.push(f);
            }
        }
        c.end()?;
    }
    if let Some(d) = &mut doc.detail
        && d.size == 0.
    {
        d.size = 10. * doc.cell;
    }
    if let Some(r) = &doc.repeat {
        if doc.turbulence.settle > 0. || doc.breakup.settle > 0. {
            return Err(Fault::new("bad_value", "A loop has no end, so its turbulence cannot settle.").fix("Leave out settle, or repeat()"));
        }
        // A loop starts in the middle of things, and ends with what was before.
        if !warmed {
            doc.warm = (r.seconds + r.blend).max(2.);
        }
        doc.warm = doc.warm.max(r.blend);
        doc.seconds = r.seconds;
    }
    if doc.sources.is_empty() {
        return Err(Fault::new("no_source", "The recipe has no source, so nothing would happen.").fix("source(\"smoke\", sphere(0.1).at(0, 0.1, 0), { smoke: 1, heat: 200 })"));
    }
    for (s, (_, line)) in doc.sources.iter().zip(&lines) {
        let thin = thin(&s.body.shape);
        if thin < doc.cell * THIN {
            return Err(Fault::new("source_too_small", format!("`{}` is {thin} m thin and a cell is {} m, so it would fall between the cells.", s.name, doc.cell))
                .fix(format!("fluid({{ cell: {} }}), or a larger shape", (thin * 0.25 * 1e4).round() / 1e4))
                .line(*line));
        }
    }
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fault(source: &str) -> Box<Fault> {
        run(source, &Map::new()).unwrap_err()
    }
    #[test]
    fn a_recipe_becomes_a_document() {
        let text = "const p = params({ size: 0.1 })\nfluid({ cell: 0.01, seconds: 2 })\nground()\nsource(\"fire\", sphere(p.size).at(0, 0.2, 0).path([[0, [0,0,0]], [1, [1,0,0]]]), { fuel: 1 })\nwind([1, 0, 0])\nvortex({ strength: 3 })";
        let made = run(text, &Map::new()).unwrap();
        assert_eq!((made.doc.cell, made.doc.ground, made.doc.wind), (0.01, Some(0.), [1., 0., 0.]));
        assert_eq!(made.doc.sources[0].body.shape, Shape::Sphere { radius: 0.1 });
        assert_eq!(made.doc.sources[0].heat, 1200.);
        assert_eq!(made.doc.forces.len(), 1);
        assert_eq!(made.params, *json!({"size":0.1}).as_object().unwrap());
        let other = run(text, json!({"size":0.3}).as_object().unwrap()).unwrap();
        assert_eq!(other.doc.sources[0].body.shape, Shape::Sphere { radius: 0.3 });
    }
    #[test]
    fn mistakes_name_their_line_and_a_way_out() {
        let f = fault("ground()\n\nsource(\"a\", sphere(0.2), { smok: 1 })");
        assert_eq!((f.code.as_str(), f.line, f.fix.as_str()), ("unknown_option", Some(3), "smoke"));
        let f = fault("source(\"a\", sphere(0.2), { smoke: -1 })");
        assert_eq!((f.code.as_str(), f.line, f.fix.as_str()), ("bad_value", Some(1), "smoke: 0"));
        assert_eq!(fault("ground()").code, "no_source");
        assert!(fault("source(\"a\", sphere(0.2), { smoke: 1 })\nbreakup({ settle: 1 })\nrepeat({ seconds: 2 })").message.contains("settle"));
        let f = fault("fluid({ cell: 0.1 })\nsource(\"a\", sphere(0.02), { smoke: 1 })");
        assert_eq!((f.code.as_str(), f.line), ("source_too_small", Some(2)));
        let f = fault("const x = {}\nsource(\"a\", sphere(x.radius), { smoke: 1 })");
        assert_eq!((f.code.as_str(), f.line), ("undefined_value", Some(2)));
        let f = fault("fluid({})\nsorce(\"a\")");
        assert_eq!((f.code.as_str(), f.line), ("recipe_failed", Some(2)));
        assert_eq!(fault("while (true) {}").code, "too_slow");
        let f = run("source(\"a\", sphere(0.2), { smoke: 1 })", json!({"hight":1}).as_object().unwrap()).unwrap_err();
        assert_eq!(f.code, "unknown_param");
    }
    #[test]
    fn detail_follows_the_cells_unless_it_has_a_size() {
        let detail = |more: &str| run(&format!("fluid({{ cell: 0.125 }})\nsource(\"a\", sphere(1), {{ smoke: 1 }})\n{more}"), &Map::new()).unwrap().doc.detail;
        assert_eq!(detail(""), None);
        assert_eq!(detail("detail()"), Some(Detail { size: 1.25, depth: 0.5, rough: 0.5, crisp: 0.5, licks: 0.5, cracks: 0. }));
        assert_eq!(detail("detail({ size: 0.5, depth: 1, rough: 0, licks: 1, cracks: 0.7 })"), Some(Detail { size: 0.5, depth: 1., rough: 0., crisp: 0.5, licks: 1., cracks: 0.7 }));
        assert_eq!(fault("source(\"a\", sphere(0.2), { smoke: 1 })\ndetail({ deep: 1 })").code, "unknown_option");
    }
    #[test]
    fn a_path_goes_through_its_keys() {
        let body = Body { shape: Shape::Sphere { radius: 1. }, at: [0., 1., 0.], turn: [0.; 3], path: vec![Key { time: 0., at: [0.; 3] }, Key { time: 1., at: [2., 0., 0.] }, Key { time: 2., at: [2., 2., 0.] }] };
        assert_eq!(body.place(1.).0, glam::vec3(2., 1., 0.));
        assert_eq!(body.place(5.), (glam::vec3(2., 3., 0.), glam::Vec3::ZERO));
        let (a, b) = (body.place(0.5).0, body.place(0.501).0);
        assert!(((b - a) / 0.001 - body.place(0.5).1).length() < 0.05);
    }
}
