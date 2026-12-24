//! Coarticulation from authored viseme cue labels into `Utterance` + `SpeechPage` records.
use super::*;
use crate::schema::{MAX_UTTERANCE_FRAMES, MAX_UTTERANCE_PAGES};

const SAMPLES: usize = MAX_UTTERANCE_FRAMES;
const WINDOWS: usize = 8_388_608;
const MAX_CUES: usize = 65_536;

pub fn schema() -> Value {
    json!({
        "source": "duration in seconds, fps 10..120, cues:[[centreSeconds,label,radiusSeconds,gain?], ...]. Sorted centres, positive radii, gain 0..1.",
        "labels": ["rest", "AA", "AE", "EE", "OH", "OO", "MBP", "FV", "TL", "SZ"],
        "limits": {
            "cues": MAX_CUES,
            "samples": SAMPLES,
            "pages": MAX_UTTERANCE_PAGES,
            "pageFrames": 64,
            "windowSamples": WINDOWS
        },
        "compile": "entities contains Utterance and SpeechPage records. Authored quality 2 uses jaw, round, spread and seal. OH, OO and MBP anticipate their centre. MBP closes over adjacent vowels. Audio analysis is separate.",
        "probe": "time in seconds, default first centre. Returns interpolated mouth, dominant cue and a two-tick Dialogue case."
    })
}

fn viseme(label: &str) -> R<[f64; 4]> {
    Ok(match label {
        "rest" => ZERO,
        "AA" => [0.94, 0.05, 0.12, 0.0],
        "AE" => [0.69, 0.03, 0.63, 0.0],
        "EE" => [0.40, 0.02, 0.89, 0.0],
        "OH" => [0.64, 0.88, 0.02, 0.0],
        "OO" => [0.26, 0.98, 0.04, 0.0],
        "MBP" => [0.0, 0.0, 0.0, 1.0],
        "FV" => [0.17, 0.05, 0.19, 0.52],
        "TL" => [0.34, 0.06, 0.23, 0.08],
        "SZ" => [0.14, 0.22, 0.48, 0.18],
        _ => return Err(format!("cues.label: unsupported viseme {label}")),
    })
}

#[derive(Clone, Default)]
struct Frame {
    mouth: [f64; 4],
    weights: f64,
    seal: f64,
    strongest: f64,
    cue: usize,
    overlap: usize,
}

impl Frame {
    fn add(&mut self, shape: [f64; 4], gain: f64, weight: f64, closure: bool, number: usize) {
        if weight <= 0.0 {
            return;
        }
        self.weights += weight;
        self.overlap += 1;
        for (x, a) in self.mouth.iter_mut().zip(shape) {
            *x += weight * (a * gain);
        }
        if closure {
            self.seal = self.seal.max(weight * gain);
        }
        if weight >= self.strongest {
            self.cue = number;
            self.strongest = weight;
        }
    }

    fn finish(&mut self) {
        for m in &mut self.mouth {
            *m /= self.weights.max(1.0);
        }
        self.mouth[3] = self.mouth[3].max(self.seal);
        for m in &mut self.mouth[..3] {
            *m *= 1.0 - self.seal;
        }
    }
}

pub fn cook(v: &Value, label: &str, compile: bool, probe: Option<&Value>, sha: &str) -> Reply {
    keys(v, "speech", "id version kind duration fps cues")?;
    let rate = uint(&v["fps"], "fps", 10, 120)?;
    let fps = rate as f64;
    let duration = num(&v["duration"], "duration", 0.0001, 86_400.0)?;
    let n = (duration * fps).ceil() as usize + 1;
    need(
        n <= SAMPLES,
        "duration",
        &format!("split at a pause to stay within {SAMPLES} frames"),
    )?;
    let cues = array(&v["cues"], "cues", 1, MAX_CUES)?;
    let mut frames = vec![Frame::default(); n];
    let mut work = 0;
    let mut last = 0.0;
    let mut labels = BTreeMap::new();
    for (index, item) in cues.iter().enumerate() {
        let path = format!("cues[{index}]");
        let row = array(item, &path, 3, 4)?;
        let centre = num(&row[0], &format!("{path}.centre"), 0.0, duration)?;
        need(centre >= last, &path, "out of order cue centres")?;
        last = centre;
        let symbol = name(&row[1], &format!("{path}.label"))?;
        let shape = viseme(symbol)?;
        *labels.entry(symbol).or_insert(0usize) += 1;
        let radius = num(&row[2], &format!("{path}.radius"), 0.0001, 86_400.0)?;
        let gain = if row.len() > 3 {
            num(&row[3], &format!("{path}.gain"), 0.0, 1.0)?
        } else {
            1.0
        };
        let lead = if matches!(symbol, "OH" | "OO" | "MBP") {
            radius * 1.34
        } else {
            radius
        };
        let start = ((centre - lead) * fps).floor().max(0.0) as usize;
        let stop = (((centre + radius) * fps).ceil() as usize + 1).min(n);
        work += stop - start;
        need(work <= WINDOWS, &path, "cue overlap budget exceeded")?;
        for (k, frame) in frames[start..stop].iter_mut().enumerate() {
            let dt = (start + k) as f64 / fps - centre;
            let r = if dt < 0.0 { lead } else { radius };
            let w = (1.0 - dt.abs() / r).clamp(0.0, 1.0);
            frame.add(
                shape,
                gain,
                w * w * (3.0 - 2.0 * w),
                symbol == "MBP",
                index + 1,
            );
        }
    }
    let mut peak = ZERO;
    let mut voiced = 0usize;
    let mut overlap = 0;
    let mut closures = 0;
    for frame in &mut frames {
        frame.finish();
        for (m, x) in peak.iter_mut().zip(frame.mouth) {
            *m = m.max(x);
        }
        overlap = overlap.max(frame.overlap);
        if frame.mouth[3] >= 0.9 {
            closures += 1;
        }
        if frame.cue != 0 {
            voiced += 1;
        }
    }
    let page_count = n.div_ceil(64);
    need(
        page_count <= MAX_UTTERANCE_PAGES,
        "duration",
        &format!("utterance exceeds {MAX_UTTERANCE_PAGES} pages"),
    )?;
    let mut report = json!({
        "fps": rate,
        "duration": duration,
        "frames": n,
        "pages": page_count,
        "quality": 2,
        "channels": ["jaw", "round", "spread", "seal"],
        "labels": labels,
        "peak": peak,
        "overlap": overlap,
        "coveredFrames": voiced,
        "closureFrames": closures,
        "windowSamples": work
    });
    if !compile && probe.is_none() {
        return Ok((report, vec![]));
    }
    let mut selected = None;
    let mut calls = Value::Null;
    let mut who = Value::Null;
    if let Some(args) = probe {
        keys(args, "args", "source time")?;
        let time = scalar(args, "time", cues[0][0].as_f64().unwrap(), 0.0, duration)?;
        let position = (time as f32) * (rate as f32);
        let a = (position as usize).min(n - 1);
        let b = (a + 1).min(n - 1);
        let t = (position - a as f32) as f64;
        let mouth = std::array::from_fn::<_, 4, _>(|k| {
            frames[a].mouth[k] + t * (frames[b].mouth[k] - frames[a].mouth[k])
        });
        let cue = frames[if t < 0.5 { a } else { b }].cue;
        let actor = actor(label);
        report["preview"] = json!({"time": time, "frame": a, "cue": cue, "mouth": mouth});
        who = json!({
            "id": actor,
            "components": {
                "Dialogue": {
                    "line": label,
                    "requested": 2,
                    "allowed": 2,
                    "channels": 15,
                    "source": time,
                    "manual": true
                }
            }
        });
        calls = json!([{"tick": 2, "method": "face", "args": {"actor": actor}}]);
        selected = Some((a / 64, b / 64));
    }
    let mut entities = vec![Value::Null];
    let mut pages = vec![Value::Null; page_count];
    for (page, block) in frames.chunks(64).enumerate() {
        if let Some((a, b)) = selected
            && page != a
            && page != b
        {
            continue;
        }
        let key = format!("{label}Page{page:03}");
        let mut data = vec![ZERO; 256];
        for (k, frame) in block.iter().enumerate() {
            data[k * 4] = frame.mouth;
            data[k * 4 + 2] = [0.0, 0.0, frame.cue as f64, (page * 64 + k) as f64 / fps];
        }
        pages[page] = json!(key);
        entities.push(json!({"id": key, "components": {"SpeechPage": {"frames": data}}}));
    }
    let track = u32::from_str_radix(&sha[..8], 16).unwrap();
    entities[0] = json!({
        "id": label,
        "components": {
            "Utterance": {"pages": pages, "size": n, "fps": rate, "quality": 2, "track": track}
        }
    });
    let file = if compile {
        product("entities", &Value::Array(entities))
    } else {
        entities.push(who);
        product("case", &standard_case(Value::Array(entities), 2, calls))
    };
    Ok((report, vec![file]))
}
