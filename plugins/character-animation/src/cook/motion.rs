//! Compact motion tables into paged `Library` + `MotionPage` (+ optional `ContactIndex`) records.
use super::*;
use crate::matcher::{sample_stride, vel_block_offset};
use crate::schema::{MAX_LIBRARY_PAGES, MAX_LIBRARY_POINTS, MAX_RIG_CHAINS};

type V = [f64; 4];
type Sample = Vec<V>;
const CAP: usize = MAX_LIBRARY_PAGES;

pub const INPUTS: [&str; 7] = [
    "samples", "samples2", "samples3", "samples4", "samples5", "samples6", "samples7",
];

pub fn schema() -> Value {
    json!({
        "source": "features, contacts, clips, fallback, required?, contactBounds?, rows? or asset plus digest. Features are fitted landmark names. Contacts set mask order. Required action IDs report gaps.",
        "clip": "{name,style?,action?,mirror?,distance?:[[time,metres]],contacts?:{node:[[start,end]]}}. mirror tags already reflected rows.",
        "samples": "Inline rows keyed by clip, or files.samples:{asset,digest,rows} from models.inspect table motion. One digest across all clips. To feed large sets, use samples, samples2 through samples7 containing disjoint clips. Each can be a saved motion source with inline rows. Each row has seconds, path [x,z,yaw], points {node:[x,y,z]}, contacts and looping. Include the final endpoint.",
        "limits": {
            "features": MAX_LIBRARY_POINTS,
            "contacts": MAX_RIG_CHAINS,
            "clips": CAP,
            "pages": CAP,
            "samplesPerPage": 16,
            "externalBytes": MAX_SAMPLES
        },
        "units": "Metres, radians, seconds, uniform sampling up to 120 Hz. Positive Z forward. Trajectory horizons 0.2, 0.4 and 0.7 seconds.",
        "compile": "entities starts with Library then MotionPage records. Set contactBounds:true for a ContactIndex alongside Library to rank pages by unavoidable support changes during clip switches. Sorted clip numbers start at 1. Fallback must be included.",
        "probe": "velocity [x,z] m/s, facing [x,z], optional style, action, mandatory contact mask, pages 1..4. Optionally supply distance (metres), segment (1-based), slope [x,z] or path [[x,z],[x,z],[x,z]] at 0.2, 0.4 and 0.7 seconds. Calls the match method."
    })
}

pub fn preset() -> Value {
    let mut data = json!({
        "id": "steps",
        "kind": "motion",
        "version": 1,
        "features": ["left", "right"],
        "contacts": ["left", "right"],
        "clips": [{"name": "wait", "action": 1}, {"name": "walk", "action": 2}],
        "fallback": "wait",
        "required": [1, 2],
        "rows": {}
    });
    for (clip, speed) in [("wait", 0.0), ("walk", 1.25)] {
        let samples = (0..=16)
            .map(|i| {
                let t = i as f64 / 16.0;
                let (phase, swing) = (t * std::f64::consts::TAU).sin_cos();
                let left = if speed > 0.0 {
                    phase.max(0.0) * 0.1
                } else {
                    0.0
                };
                let right = if speed > 0.0 {
                    (-phase).max(0.0) * 0.1
                } else {
                    0.0
                };
                let z = swing * speed * 0.16;
                let contacts = if speed == 0.0 || i % 8 == 0 {
                    vec!["left", "right"]
                } else if i < 8 {
                    vec!["right"]
                } else {
                    vec!["left"]
                };
                json!({
                    "seconds": t,
                    "looping": true,
                    "path": [0, speed * t, 0],
                    "points": {"left": [0.15, left, z], "right": [-0.15, right, -z]},
                    "contacts": contacts
                })
            })
            .collect();
        data["rows"][clip] = Value::Array(samples);
    }
    data
}

struct Point {
    time: f64,
    path: [f64; 3],
    landmarks: Vec<[f64; 3]>,
    mask: usize,
}

struct Descriptor<'a> {
    name: &'a str,
    style: usize,
    action: usize,
    mirror: bool,
    curve: Vec<[f64; 2]>,
    contacts: BTreeMap<usize, Vec<[f64; 2]>>,
}

fn descriptor<'a>(v: &'a Value, nodes: &[&str]) -> R<Descriptor<'a>> {
    keys(v, "clip", "name style action distance mirror contacts")?;
    let clip = name(&v["name"], "clip.name")?;
    let mut curve = Vec::new();
    if let Some(a) = v.get("distance") {
        let mut previous = -1.0;
        for (i, q) in array(a, "distance", 2, 4096)?.iter().enumerate() {
            let key = vecn::<2>(q, "distance point", -10_000.0, 10_000.0)?;
            need(
                key[0] > previous && (i != 0 || key[0] == 0.0) && key[0] <= 86_400.0,
                "distance",
                "times must begin at zero and increase",
            )?;
            curve.push(key);
            previous = key[0];
        }
    }
    let mut contacts = BTreeMap::new();
    if let Some(a) = v.get("contacts") {
        for (key, overrides) in obj(a, "clip.contacts")? {
            let k = nodes
                .iter()
                .position(|x| *x == key)
                .ok_or("clip.contacts: unknown landmark")?;
            let mut windows = Vec::new();
            for span in array(overrides, "clip.contacts", 0, 1024)? {
                let pair = vecn::<2>(span, "contact span", 0.0, 86_400.0)?;
                need(pair[1] >= pair[0], "clip.contacts", "reversed contact span")?;
                windows.push(pair);
            }
            contacts.insert(k, windows);
        }
    }
    Ok(Descriptor {
        name: clip,
        curve,
        contacts,
        mirror: flag(v, "mirror")?,
        style: count(v, "style", 1, 1, 10_000)?,
        action: count(v, "action", 1, 1, 10_000)?,
    })
}

fn turn(x: f64, z: f64, yaw: f64) -> [f64; 2] {
    let (s, c) = yaw.sin_cos();
    [c * x + s * z, c * z - s * x]
}

struct Cycle {
    points: Vec<Point>,
    looping: bool,
    duration: f64,
    step: f64,
    n: usize,
}

impl Cycle {
    fn read(data: &Value, desc: &Descriptor<'_>, features: &[&str], contacts: &[&str]) -> R<Self> {
        let rows = array(data, desc.name, 2, 65_537)?;
        let looping = rows[0]["looping"]
            .as_bool()
            .ok_or("rows.looping: expected a boolean")?;
        let n = rows.len() - 1;
        let duration = num(&rows[n]["seconds"], "duration", 0.04, 86_400.0)?;
        let step = duration / n as f64;
        need(
            (0.01..=120.00001).contains(&(1.0 / step)),
            desc.name,
            "unsupported sample frequency",
        )?;
        if let Some(last) = desc.curve.last() {
            need(
                (last[0] - duration).abs() <= 0.001,
                "distance",
                "last point must match clip duration",
            )?;
        }
        for span in desc.contacts.values().flatten() {
            need(
                span[1] <= duration + 0.001,
                "contacts",
                "window ends after clip",
            )?;
        }
        let mut points = Vec::with_capacity(rows.len());
        let mut previous = -1.0;
        for (i, row) in rows.iter().enumerate() {
            let path = format!("{}[{i}]", desc.name);
            keys(
                row,
                &path,
                "clip frame kind looping seconds path points contacts",
            )?;
            if let Some(c) = row.get("clip") {
                need(name(c, "clip")? == desc.name, &path, "clip name changed")?;
            }
            if let Some(f) = row.get("frame") {
                need(
                    uint(f, "frame", 0, 65_536)? == i,
                    &path,
                    "missing or duplicate frame",
                )?;
            }
            let time = num(&row["seconds"], &path, 0.0, 86_400.0)?;
            need(
                time > previous
                    && (time - i as f64 * step).abs() <= 0.0001
                    && row["looping"] == looping,
                &path,
                "require ordered uniform samples with one loop flag",
            )?;
            previous = time;
            let map = obj(&row["points"], "row.points")?;
            let mut landmarks = vec![[0.0; 3]; features.len()];
            for (j, node) in features.iter().enumerate() {
                let vec = map
                    .get(*node)
                    .ok_or_else(|| format!("{path}: missing feature {node}"))?;
                landmarks[j] = vecn(vec, node, -10_000.0, 10_000.0)?;
            }
            let planted = array(&row["contacts"], "row.contacts", 0, MAX_RIG_CHAINS)?;
            let mut mask = 0usize;
            for contact in planted {
                let k = name(contact, "row.contacts")?;
                if let Some(j) = contacts.iter().position(|node| *node == k)
                    && j < 24
                {
                    mask |= 1usize << j;
                }
            }
            for (&j, ranges) in &desc.contacts {
                if j >= 24 {
                    continue;
                }
                if ranges.iter().any(|[a, b]| *a <= time && time <= *b) {
                    mask |= 1usize << j;
                } else {
                    mask &= !(1usize << j);
                }
            }
            points.push(Point {
                time,
                path: vecn(&row["path"], "row.path", -10_000.0, 10_000.0)?,
                landmarks,
                mask,
            });
        }
        Ok(Self {
            points,
            looping,
            duration,
            step,
            n,
        })
    }

    fn forecast(&self, i: usize, dt: f64) -> [f64; 3] {
        let current = &self.points[i];
        let end = current.time + dt;
        let loops = if self.looping {
            (end / self.duration).floor() as usize
        } else {
            0
        };
        let at = ((end - loops as f64 * self.duration) / self.step).clamp(0.0, self.n as f64);
        let j = (at as usize).min(self.n - 1);
        let [stride_x, stride_z, turning] = self.points[self.n].path;
        let (mut x, mut z, mut yaw) = (0.0, 0.0, 0.0);
        for _ in 0..loops {
            let [dx, dz] = turn(stride_x, stride_z, yaw);
            x += dx;
            z += dz;
            yaw += turning;
        }
        let (a, b) = (self.points[j].path, self.points[j + 1].path);
        let [u, v, r] = std::array::from_fn(|k| a[k] + (b[k] - a[k]) * (at - j as f64));
        let [dx, dz] = turn(u, v, yaw);
        let [p, q, h] = current.path;
        let [sx, sz] = turn(x + dx - p, z + dz - q, -h);
        [sx, sz, yaw + r - h]
    }

    fn samples(&self, desc: &Descriptor<'_>, feature_count: usize) -> R<(Vec<Sample>, Vec<f64>)> {
        let end = self.points[self.n].path;
        let mut samples = Vec::new();
        let mut sections = vec![0.0];
        let mut sign = 0.0;
        let mut previous = 0.0;
        for i in 0..(if self.looping { self.n } else { self.n + 1 }) {
            let r = &self.points[i];
            let early = self.forecast(i, 0.2);
            let mid = self.forecast(i, 0.4);
            let late = self.forecast(i, 0.7);
            let velocity = self.forecast(i, self.step);
            let metric = if desc.curve.is_empty() {
                (end[0] - r.path[0]).hypot(end[1] - r.path[1])
            } else {
                let mut d = desc.curve.last().unwrap()[1];
                for pair in desc.curve.windows(2) {
                    let [t, a] = pair[0];
                    let [u, b] = pair[1];
                    if r.time <= u {
                        d = a + (b - a) * ((r.time - t) / (u - t));
                        break;
                    }
                }
                d
            };
            let delta = metric - previous;
            if i > 0 && delta.abs() > 0.00001 {
                if sign * delta < 0.0 {
                    sections.push(r.time);
                }
                sign = delta;
            }
            previous = metric;
            let stride = sample_stride(feature_count);
            let vel_row_base = 4 + vel_block_offset(feature_count);
            let mut sample = vec![ZERO; stride];
            sample[0] = [r.time, self.duration, r.mask as f64, metric];
            sample[1] = [
                velocity[0] / self.step,
                velocity[1] / self.step,
                late[2].sin(),
                late[2].cos(),
            ];
            sample[2] = [early[0], early[1], mid[0], mid[1]];
            sample[3] = [late[0], late[1], sections.len() as f64, late[2]];
            let (a, b) = if self.looping {
                ((i + self.n - 1) % self.n, (i + 1) % self.n)
            } else {
                (i.saturating_sub(1), (i + 1).min(self.n))
            };
            let dt = if self.looping {
                2.0 * self.step
            } else {
                (b - a) as f64 * self.step
            };
            for k in 0..feature_count {
                let prior = self.points[a].landmarks[k];
                let next = self.points[b].landmarks[k];
                let [x, y, z] = r.landmarks[k];
                sample[k + 4] = [x, y, z, (next[1] - prior[1]) / dt];
                sample[vel_row_base + k / 2][(k % 2) * 2] = (next[0] - prior[0]) / dt;
                sample[vel_row_base + k / 2][(k % 2) * 2 + 1] = (next[2] - prior[2]) / dt;
            }
            need(
                sample.iter().flatten().all(|x| x.abs() <= 10_000.0),
                desc.name,
                "motion feature exceeds runtime range",
            )?;
            samples.push(sample);
        }
        Ok((samples, sections))
    }
}

fn case(mut items: Vec<Value>, label: &str, args: &Value, contacts: usize) -> R<Value> {
    keys(
        args,
        "args",
        "source velocity facing style action mandatory pages distance segment path slope",
    )?;
    let [x, z] = vec_or(args, "velocity", [0.0, 1.25], -10_000.0, 10_000.0)?;
    let [fx, fz] = vec_or(args, "facing", [0.0, 1.0], -1.0, 1.0)?;
    need(norm(&[fx, fz]) > 0.0001, "facing", "zero direction")?;
    let (style, action) = (
        count(args, "style", 0, 0, 10_000)?,
        count(args, "action", 0, 0, 10_000)?,
    );
    let max_mask = if contacts >= 24 {
        (1usize << 24) - 1
    } else {
        (1usize << contacts) - 1
    };
    let mask = count(args, "mandatory", 0, 0, max_mask)?;
    let pages = count(args, "pages", 2, 1, 4)?;
    let segment = count(args, "segment", 0, 0, 65_536)?;
    let distance = scalar(args, "distance", 0.0, -10_000.0, 10_000.0)?;
    let [gx, gz] = vec_or(args, "slope", [0.0; 2], -100.0, 100.0)?;
    let mut path = [[0.2 * x, 0.2 * z], [0.4 * x, 0.4 * z], [0.7 * x, 0.7 * z]];
    if let Some(points) = args.get("path") {
        for (i, row) in array(points, "path", 3, 3)?.iter().enumerate() {
            path[i] = vecn(row, "path point", -10_000.0, 10_000.0)?;
        }
    }
    let input = json!([
        [x, z, fx, fz],
        [path[0][0], path[0][1], path[1][0], path[1][1]],
        [
            path[2][0],
            path[2][1],
            u8::from(args.get("path").is_some()),
            u8::from(args.get("distance").is_some())
        ],
        [style, action, mask, distance],
        [pages, 5, 0.18, 0],
        [gx, gz, segment, 0]
    ]);
    let actor = actor(label);
    items.push(json!({
        "id": actor,
        "components": {
            "Mover": {"library": label, "input": input},
            "MotionDetails": {}
        }
    }));
    Ok(standard_case(
        Value::Array(items),
        1,
        json!([{"tick": 1, "method": "match", "args": {"actor": actor}}]),
    ))
}

pub fn cook(
    v: &Value,
    label: &str,
    compile: bool,
    probe: Option<&Value>,
    files: &Files<'_>,
    editing: bool,
) -> Reply {
    keys(
        v,
        "motion",
        "id version kind features contacts clips fallback required rows asset digest contactBounds",
    )?;
    let features = unique(
        array(&v["features"], "features", 1, MAX_LIBRARY_POINTS)?,
        "features",
    )?;
    let contacts = unique(rows(v, "contacts", MAX_RIG_CHAINS)?, "contacts")?;
    let bounded = flag(v, "contactBounds")?;
    let mut clips = BTreeMap::new();
    let mut actions = BTreeSet::new();
    for clip in array(&v["clips"], "clips", 1, CAP)? {
        let meta = descriptor(clip, &contacts)?;
        actions.insert(meta.action);
        need(
            clips.insert(meta.name, meta).is_none(),
            "clips",
            "duplicate name",
        )?;
    }
    let mut missing = BTreeSet::new();
    for a in rows(v, "required", CAP)? {
        let action = uint(a, "required", 1, 10_000)?;
        if !actions.contains(&action) {
            missing.insert(action);
        }
    }
    let mut names = vec![""];
    names.extend(clips.keys().copied());
    let fallback = name(&v["fallback"], "fallback")?;
    let fallback = names
        .iter()
        .position(|n| *n == fallback)
        .ok_or("fallback: missing clip")?;
    let mut report = json!({
        "clips": names,
        "features": features,
        "contacts": contacts,
        "missingActions": missing,
        "fallback": fallback
    });
    let mut samples = Obj::new();
    let external = files.keys().any(|k| k != "source");
    let inline = v.get("rows");
    if inline.is_none() || v.get("asset").is_some() || v.get("digest").is_some() {
        id(&v["asset"], "asset")?;
        let digest = name(&v["digest"], "digest")?;
        need(
            digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
            "digest",
            "expected a SHA-256 digest",
        )?;
        report["asset"] = v["asset"].clone();
        report["digest"] = json!(digest);
    }
    let tracks = if let Some(d) = inline {
        need(!external, "rows", "choose inline or external samples")?;
        obj(d, "rows")?
    } else {
        if editing && !external {
            report["requiresSamples"] = json!(true);
            report["validated"] = json!("descriptors only");
            return Ok((report, vec![]));
        }
        need(
            files.contains_key("samples"),
            "files.samples",
            "supply model motion rows",
        )?;
        let mut identities = Obj::new();
        let mut bytes = 0usize;
        for input in INPUTS {
            let Some(data) = files.get(input) else {
                continue;
            };
            bytes += data.len();
            need(
                bytes <= MAX_SAMPLES,
                "samples",
                "combined input exceeds sample byte limit",
            )?;
            let mut part = read(data, input, MAX_SAMPLES)?;
            if part.get("kind").is_some() {
                keys(
                    &part,
                    input,
                    "id version kind features contacts clips fallback required rows asset digest contactBounds",
                )?;
                need(
                    part["kind"] == "motion" && part["version"] == 1,
                    input,
                    "expected a version 1 motion document",
                )?;
                id(&part["id"], "samples.id")?;
            } else {
                keys(&part, input, "asset digest rows")?;
            }
            need(
                v["asset"] == part["asset"] && v["digest"] == part["digest"],
                input,
                "asset or digest mismatch",
            )?;
            let set = part["rows"]
                .as_object_mut()
                .ok_or_else(|| format!("{input}: missing rows"))?;
            need(
                !set.is_empty() && set.len() <= CAP,
                input,
                "empty or oversized clip set",
            )?;
            for (key, rows) in std::mem::take(set) {
                need(
                    samples.insert(key, rows).is_none(),
                    input,
                    "duplicate source clip",
                )?;
            }
            identities.insert(input.into(), json!(format!("{:x}", Sha256::digest(data))));
        }
        report["sampleInputs"] = Value::Object(identities);
        &samples
    };
    need(
        tracks.len() == clips.len() && tracks.keys().all(|k| clips.contains_key(k.as_str())),
        "rows",
        "clip set mismatch",
    )?;
    let stride = sample_stride(features.len());
    let mut tags = Vec::new();
    let mut common = Vec::new();
    let mut format = Vec::new();
    let mut centroid = Vec::new();
    let mut span = Vec::new();
    let mut page_names = Vec::new();
    let mut items = vec![Value::Null];
    let mut analysis = Obj::new();
    let mut count = 0;
    let mut total = 0;
    for (clip, (&key, meta)) in clips.iter().enumerate() {
        let cycle = Cycle::read(&tracks[key], meta, &features, &contacts)?;
        let n = cycle.n + usize::from(!cycle.looping);
        need(
            count + n.div_ceil(16) <= CAP,
            "clips",
            &format!("library exceeds {CAP} pages, split by style"),
        )?;
        let (samples, sections) = cycle.samples(meta, features.len())?;
        total += samples.len();
        analysis.insert(
            key.into(),
            json!({
                "loop": cycle.looping,
                "samples": n,
                "duration": cycle.duration,
                "segments": sections.len(),
                "sections": sections
            }),
        );
        for (part, chunk) in samples.chunks(16).enumerate() {
            let id = format!("{label}{count:03}");
            let mut mask = if cycle.looping { 4096 } else { 0 };
            if meta.mirror {
                mask |= 8192;
            }
            let (mut low, mut high) = (f64::MAX, f64::MIN);
            let mut page_common = chunk
                .first()
                .map_or(0usize, |s| s[0][2] as usize);
            let mut page_centroid = ZERO;
            for sample in chunk {
                page_common &= sample[0][2] as usize;
                mask |= sample[0][2] as usize;
                low = low.min(sample[0][3]);
                high = high.max(sample[0][3]);
                for (x, y) in page_centroid.iter_mut().zip(sample[1]) {
                    *x += y;
                }
            }
            for x in &mut page_centroid {
                *x /= chunk.len() as f64;
            }
            common.push(page_common);
            centroid.push(page_centroid);
            tags.push([
                (clip + 1) as f64,
                meta.style as f64,
                meta.action as f64,
                mask as f64,
            ]);
            span.push([low, high, chunk[0][3][2], chunk.last().unwrap()[3][2]]);
            format.push([
                chunk.len() as f64,
                (part * 16) as f64,
                (1.0 / cycle.step).min(120.0),
                n as f64,
            ]);
            if compile || probe.is_some() {
                let mut data = chunk
                    .iter()
                    .flat_map(|s| s.iter().copied())
                    .collect::<Vec<_>>();
                data.resize(16 * stride, ZERO);
                page_names.push(json!(id));
                items.push(json!({"id": id, "components": {"MotionPage": {"samples": data}}}));
            } else {
                page_names.push(Value::Null);
            }
            count += 1;
        }
    }
    let page_bytes = 16 * stride * 16;
    let contact_index_bytes = if bounded { 4 * count } else { 0 };
    report["analysis"] = Value::Object(analysis);
    report["pages"] = json!(count);
    report["samples"] = json!(total);
    report["componentBytes"] = json!(page_bytes * count + 4 * (17 * count + 7) + contact_index_bytes);
    if bounded {
        report["contactIndexBytes"] = json!(contact_index_bytes);
    }
    let mut products = vec![];
    if compile || probe.is_some() {
        let library = json!({
            "count": count,
            "points": features.len(),
            "tags": tags,
            "format": format,
            "centroid": centroid,
            "span": span,
            "pages": page_names,
            "fallback": fallback
        });
        items[0] = json!({"id": label, "components": {"Library": library}});
        if bounded {
            items[0]["components"]["ContactIndex"] = json!({"common": common});
        }
        if let Some(args) = probe {
            products.push(product("case", &case(items, label, args, contacts.len())?));
        } else {
            products.push(product("entities", &Value::Array(items)));
        }
    }
    Ok((report, products))
}
