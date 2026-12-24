//! Native offline Audio cooker replacing the legacy 1.10 MiB `cook.wasm`.
//! Deterministic, pure-Rust dispatch for `describe`, `validate`, `edit`,
//! `analyze`, and `arrange` with zero device, filesystem, or clock access.
use crate::{
    DSP_LIBRARY_JSON, MAX_FRAMES, MAX_LIVE, MAX_WORK, RATE, analysis, arrange, charts, clicks,
    recipe, sound, valid_cook_id, wav,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use world::Result;

pub const MAX_WIRE: usize = 512 << 20;
pub const MAX_HEADER: usize = 16 << 20;
pub const MAX_FILES: usize = 1024;
pub const MAX_DOCUMENT_BYTES: usize = 16 * 1024 * 1024;

pub type Files<'a> = BTreeMap<String, &'a [u8]>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Product {
    pub id: String,
    pub mime: String,
    pub data: Vec<u8>,
}

impl Product {
    pub fn new(id: &str, mime: &str, data: Vec<u8>) -> Self {
        Self {
            id: id.into(),
            mime: mime.into(),
            data,
        }
    }
}

pub type Reply = Result<(Value, Vec<Product>)>;

pub fn hash(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(64);
    const HEX: &[u8] = b"0123456789abcdef";
    for byte in digest {
        out.push(HEX[usize::from(byte >> 4)] as char);
        out.push(HEX[usize::from(byte & 15)] as char);
    }
    out
}

pub(crate) fn parse<T: serde::de::DeserializeOwned>(v: &Value) -> Result<T> {
    serde_json::from_value(v.clone()).map_err(|e| e.to_string())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Branch {
    revision: String,
    name: Option<String>,
    #[serde(default)]
    append: Vec<recipe::Step>,
    #[serde(default)]
    sources: BTreeMap<String, recipe::Source>,
    compare: Option<String>,
    output: Option<String>,
    images: Option<bool>,
    reference_audio: Option<bool>,
    scan_clicks: Option<bool>,
}

/// A stored document is a complete recipe, including the expected input
/// hashes. Empty arguments replay it. New edits append nodes and point
/// at a new output. Never modify nodes in the parent revision.
fn document(base: Option<&&[u8]>, args: &Value) -> Result<recipe::Args> {
    let Some(bytes) = base else {
        return parse(args);
    };
    let mut old: recipe::Args =
        serde_json::from_slice(bytes).map_err(|e| format!("invalid recipe document: {e}"))?;
    if old.sources.values().any(|s| !recipe::digest(&s.sha256)) {
        return Err("recipe documents must pin each source SHA-256".into());
    }
    if args.as_object().is_some_and(|o| o.is_empty()) {
        return Ok(old);
    }
    let branch: Branch = parse(args)?;
    for (id, source) in branch.sources {
        if old.sources.insert(id.clone(), source).is_some() {
            return Err(format!("a branch cannot replace inherited source {id}"));
        }
    }
    old.parent = Some(old.revision);
    old.parent_hash = Some(hash(bytes));
    old.revision = branch.revision;
    if let Some(name) = branch.name {
        old.name = name;
    }
    if let Some(compare) = branch.compare {
        old.compare = Some(compare);
    }
    if let Some(images) = branch.images {
        old.images = images;
    }
    if let Some(reference) = branch.reference_audio {
        old.reference_audio = reference;
    }
    if let Some(scan) = branch.scan_clicks {
        old.scan_clicks = scan;
    }
    old.output = branch
        .output
        .or_else(|| branch.append.last().map(|s| s.id.clone()))
        .or(old.output);
    old.steps.extend(branch.append);
    Ok(old)
}

pub fn handler(method: &str, arguments: &Value, files: &Files<'_>) -> Reply {
    if files.len() > MAX_FILES {
        return Err("too many inputs".into());
    }
    let edit = match method {
        "describe" => return describe(arguments, files),
        "arrange" => return arrange::arrange(arguments, files),
        "edit" | "validate" => true,
        "analyze" => false,
        _ => return Err("unknown audio method".into()),
    };
    if !edit && files.contains_key("recipe") {
        return Err("analyze accepts WAV inputs only".into());
    }
    let mut args = document(files.get("recipe"), arguments)?;
    let mut inputs = BTreeMap::new();
    for (id, &data) in files {
        if id == "recipe" {
            continue;
        }
        if !valid_cook_id(id) {
            return Err("invalid input clip ID".into());
        }
        if files.contains_key("recipe") && !args.sources.contains_key(id) {
            return Err(format!(
                "additional input {id} must be named in branch sources"
            ));
        }
        let meta = args.sources.entry(id.clone()).or_default();
        let mut reader = wav::Input::read(data, meta.range).map_err(|e| format!("{id}: {e}"))?;
        meta.bind(&hash(data), &mut reader)
            .map_err(|e| format!("{id}: {e}"))?;
        inputs.insert(id.clone(), reader);
    }
    let mut names = inputs.keys();
    let first = names.next().map(String::as_str).unwrap_or("");
    let last = names.next_back().map(String::as_str).unwrap_or(first);
    if first.is_empty() && (!edit || args.steps.is_empty()) {
        return Err("a source WAV or synth step is required".into());
    }
    let plan = args.plan(&inputs, first, last, edit)?;
    // Serialize through Value so key ordering agrees with the engine's
    // document store. The recipe can outlive a particular private receipt.
    let raw = serde_json::to_vec(&json!(args)).map_err(|e| e.to_string())?;
    if raw.len() > MAX_DOCUMENT_BYTES {
        return Err("audio document exceeds 16 MiB".into());
    }
    let digest = hash(&raw);
    let order: Vec<_> = plan
        .order
        .iter()
        .map(|&i| args.steps[i].id.as_str())
        .collect();
    let schedule = json!({
        "frames": plan.frames, "processed": order,
        "workUnits": plan.work, "workLimit": MAX_WORK, "peakFrames": plan.peak_frames,
        "liveFrameLimit": MAX_LIVE, "clipFrameLimit": MAX_FRAMES
    });
    if method == "validate" {
        return Ok((
            json!({
                "version": 1, "stage": "preflight", "recipeSha256": digest,
                "plan": schedule, "output": plan.output, "compare": plan.compare,
                "sources": args.sources, "rendered": false
            }),
            vec![],
        ));
    }
    let mut products = vec![Product::new("source", "application/json", raw)];
    let mut bank = plan.render(&args, &inputs)?;
    let mut after = bank.remove(&plan.output).ok_or("missing render")?;
    let meta = wav::quantize(&mut after);
    let kernel = analysis::Kernel::new();
    let measure = |clip: &sound::Clip, meta| {
        let mut measurement = analysis::measure(&kernel, clip, meta, args.images);
        if args.scan_clicks {
            measurement.report["clicks"] = clicks::scan(&clip.data);
        }
        measurement
    };
    let result = measure(&after, meta);
    products.push(Product::new("result", "audio/wav", wav::encode(&after)));
    let mut reference = None;
    if let Some(id) = &plan.compare {
        if id != &plan.output {
            let mut before = bank.remove(id).ok_or("missing comparison clip")?;
            let meta = wav::quantize(&mut before);
            let measurement = measure(&before, meta);
            if args.reference_audio {
                products.push(Product::new("before", "audio/wav", wav::encode(&before)));
            }
            reference = Some((before, measurement));
        } else if args.reference_audio {
            products.push(Product::new("before", "audio/wav", wav::encode(&after)));
        }
    }
    let baseline = reference
        .as_ref()
        .map(|(a, b)| (a, b))
        .or_else(|| plan.compare.as_ref().map(|_| (&after, &result)));
    let delta = baseline.map(|(a, m)| analysis::delta(a, &after, &m.report, &result.report));
    if args.images {
        let mut rows = vec![];
        if let Some(pair) = baseline {
            rows.push(pair);
        }
        rows.push((&after, &result));
        products.push(Product::new(
            "waveform",
            "image/png",
            charts::draw(&rows, false),
        ));
        products.push(Product::new(
            "spectrogram",
            "image/png",
            charts::draw(&rows, true),
        ));
    }
    let report = json!({
        "version": 1, "name": args.name, "revision": args.revision, "parent": args.parent,
        "parentHash": args.parent_hash, "recipeSha256": digest, "sources": args.sources,
        "output": plan.output, "compare": plan.compare, "after": result.report,
        "before": baseline.map(|(_, m)| &m.report), "difference": delta,
        "clock": {
            "sampleRate": RATE, "layout": "stereo", "encoding": "pcm16",
            "units": "frames", "ranges": "halfOpen", "origin": "offline"
        },
        "plan": schedule, "live": {"available": false, "reason": "offline measurement of delivered PCM"}
    });
    let head = serde_json::to_vec(&report)
        .map_err(|e| e.to_string())?
        .len()
        + 4096;
    if head > MAX_HEADER || head + products.iter().map(|p| p.data.len()).sum::<usize>() > MAX_WIRE {
        return Err("authoring output exceeds packet budget".into());
    }
    Ok((report, products))
}

pub fn describe(args: &Value, files: &Files<'_>) -> Reply {
    if !args.as_object().is_some_and(|o| o.is_empty()) || !files.is_empty() {
        return Err("describe takes no options or files".into());
    }
    fn example(raw: &str) -> Result<Value> {
        serde_json::from_str(raw).map_err(|e| e.to_string())
    }
    let about = json!({
        "version": 1,
        "clock": {
            "sampleRate": RATE, "layout": "stereo", "units": "frames", "end": "exclusive",
            "sourceRange": "native frame clock before resampling", "delivery": "PCM16 RIFF/WAVE"
        },
        "limits": {
            "files": MAX_FILES, "steps": recipe::MAX_STEPS, "clipFrames": MAX_FRAMES, "liveFrames": MAX_LIVE,
            "workUnits": MAX_WORK, "packetBytes": MAX_WIRE, "documentBytes": MAX_DOCUMENT_BYTES,
            "markers": sound::CUES, "loops": sound::LOOPS, "voicesPerSynth": crate::synth::MAX_VOICES, "pointsPerControl": crate::synth::MAX_CONTROL_POINTS
        },
        "methods": {
            "arrange": "Compile a music and acoustic controller with its continuous graphs. Set doppler:{} on a sustained emitter to follow motion. See examples.flyby.",
            "edit": "Send WAVs plus a revision and steps. A synth step can generate its own input. Use repairClicks on reviewed channels and frame ranges.",
            "validate": "Plan a graph without a render. Sample validity, output clipping and VM cost require a render.",
            "analyze": "Send WAV files. Name compare and output for an ordered A/B comparison. Set scanClicks:true for per-channel impulse candidates."
        },
        "operators": [
            "trim", "split", "splice", "concat", "crossfade", "fade", "reverse", "gain",
            "normalize", "pitch", "stretch", "eq", "filter", "compress", "distort", "delay", "reverb",
            "layer", "markers", "loop", "synth", "repairClicks"
        ],
        "waves": ["sine", "triangle", "square", "sawtooth", "white", "pink", "brown"],
        "workflow": {
            "apply": "audio.configure or scene.patch with compiled graphs/config",
            "branch": "Bind input recipe to the document and supply the same WAVs plus a new revision and append or output.",
            "replay": "Same document and WAVs with empty args",
            "bake": "Import or retain rendered result WAV with a new asset ID and rights",
            "live": "Use runtime.audition and runtime.audioCapture on an attached development game"
        },
        "examples": {
            "loop": example(include_str!("../examples/loop.json"))?,
            "clicks": example(include_str!("../examples/clicks.json"))?,
            "arrangement": example(include_str!("../examples/hall.json"))?,
            "flyby": example(include_str!("../examples/flyby.json"))?,
            "generated": example(include_str!("../examples/chord.json"))?,
            "continuous": example(include_str!("../examples/glass.json"))?
        },
        "dsp": example(DSP_LIBRARY_JSON)?
    });
    Ok((about, vec![]))
}
