//! Development-only Web Audio observations. No device or microphone access.
//! Use immutable revision-owned content for auditions. The control operation
//! is logged separately and never edits the authored project.
use super::*;
use std::collections::BTreeSet;
mod bindings;
pub(super) mod measure;

const LIMIT: u32 = 48_000 * 600;
const BUSES: [&str; 6] = ["master", "music", "ambient", "effects", "dialogue", "ui"];

pub(super) fn buses(a: &Value) -> Result<Vec<String>> {
    let rows: Vec<String> =
        serde_json::from_value(a.get("buses").cloned().unwrap_or_else(|| json!(["master"])))?;
    let mut keys = BTreeSet::new();
    ensure!(
        !rows.is_empty() && rows.len() <= 5,
        "select master or 1–5 separate buses"
    );
    for row in &rows {
        ensure!(
            BUSES.contains(&row.as_str()) && keys.insert(row),
            "invalid or duplicate audio bus {row}"
        );
        ensure!(
            row != "master" || rows.len() == 1,
            "master already includes all buses"
        );
    }
    Ok(rows)
}

fn events(a: &Value, n: u32) -> Result<Value> {
    let mut events = a.get("events").cloned().unwrap_or_else(|| json!([]));
    let list = events.as_array_mut().context("events must be an array")?;
    ensure!(list.len() <= 1024, "at most 1024 scheduled events");
    let mut last = 0;
    for row in list {
        let keys = row.as_object().context("each event must be an object")?;
        for k in keys.keys() {
            ensure!(
                matches!(
                    k.as_str(),
                    "offset"
                        | "cue"
                        | "gain"
                        | "bus"
                        | "pitch"
                        | "instance"
                        | "at"
                        | "range"
                        | "priority"
                        | "parameter"
                        | "value"
                        | "stop"
                        | "repeat"
                ),
                "unknown audition event field {k}"
            )
        }
        let offset = row.int("offset", 0)?;
        ensure!(
            offset >= last && offset < n,
            "events need ordered offsets within the sample interval"
        );
        last = offset;
        ensure!(
            ["cue", "parameter", "stop"]
                .iter()
                .filter(|s| row.get(**s).is_some())
                .count()
                == 1,
            "each event needs exactly one cue, parameter or stop"
        );
        for k in ["cue", "parameter", "instance", "stop"] {
            if row.get(k).is_some() {
                id(row.text(k)?)?;
            }
        }
        if row.get("cue").is_none() {
            ensure!(
                keys.keys()
                    .all(|k| matches!(k.as_str(), "offset" | "parameter" | "value" | "stop")),
                "unexpected control fields"
            );
        }
        ensure!(
            row.get("parameter").is_some() == row.get("value").is_some(),
            "a parameter needs a numeric value"
        );
        if row.get("bus").is_some() {
            ensure!(BUSES[1..].contains(&row.text("bus")?), "invalid event bus")
        }
        ensure!(
            row.int("priority", 1)? <= 5 && (1..=8).contains(&row.int("repeat", 1)?),
            "priority 0–5 and repeat 1–8"
        );
        for (k, min, max) in [
            ("gain", 0., 3.),
            ("pitch", 0.22, 4.),
            ("range", 0.1, 10000.),
            ("value", -1e8, 1e8),
        ] {
            ensure!(
                row.get(k)
                    .is_none_or(|x| x.as_f64().is_some_and(|v| (min..=max).contains(&v))),
                "invalid event {k}"
            )
        }
        if let Some(at) = row.get("at") {
            let p: [f32; 3] = serde_json::from_value(at.clone())?;
            ensure!(
                p.iter().all(|x| x.is_finite()),
                "invalid event coordinates"
            )
        }
    }
    Ok(events)
}

// Payloads travel only inside the per-instance 0700 socket folder. The page
// receives verified bytes, never a path or a project credential.
struct Payload(PathBuf);
impl Drop for Payload {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn candidate(db: &Db, h: &Host, a: &Value, q: &mut Value) -> Result<Payload> {
    let cue = id(a.text("cue")?)?;
    let revision = a.opt("revision").unwrap_or(&h.revision);
    let project = store::read(&db.sql, revision)?;
    let config = crate::audio::effective(&project);
    let fallback = &config["cues"][cue];
    let one = a.get("asset").is_some() as u32 + a.get("graph").is_some() as u32;
    ensure!(one <= 1, "choose a WAV asset or a graph");
    let mut info = json!({"revision":revision,"cue":cue,"preview":store::token(&db.sql,"aud")?});
    let data = if let Some(key) = a
        .opt("asset")
        .or_else(|| (one == 0).then(|| fallback["file"].as_str()).flatten())
    {
        ensure!(a.get("sampleBindings").is_none(), "sampleBindings requires a graph preview");
        let asset = project
            .assets
            .get(id(key)?)
            .context("missing preview asset in revision")?;
        ensure!(asset.format == "wav", "choose a WAV asset");
        let data = crate::assets::bytes(&db.root, asset)?;
        info["kind"] = json!("wav");
        info["asset"] = json!(key);
        info["digest"] = json!(asset.digest);
        info["pcm"] = crate::audio::budget::pcm_with_budget(&data, project.budgets().assets)?;
        data
    } else {
        let key = a
            .opt("graph")
            .or_else(|| fallback["graph"].as_str())
            .unwrap_or(cue);
        let audio = crate::audio::linked(&project, &config)?;
        let node = audio["graphs"]
            .get(id(key)?)
            .context("missing preview graph in revision")?;
        world::audio::validate(&audio).map_err(anyhow::Error::msg)?;
        info["kind"] = json!("graph");
        info["graph"] = json!(key);
        let mut bank = json!({"graphs":{(key):node},"cues":{(cue):{"graph":key}}});
        for k in ["parameters", "voiceLimits"] {
            if let Some(v) = audio.get(k) {
                bank[k] = v.clone()
            }
        }
        bindings::encode(
            db,
            &h.revision,
            &project,
            &bank,
            a.get("sampleBindings"),
            &mut info,
        )?
    };
    ensure!(data.len() <= 128 * 1024 * 1024, "audition exceeds 128 MiB");
    let hash = pack::sha(&data);
    if let Some(pin) = a.opt("sha256") {
        ensure!(pin == hash, "preview checksum mismatch")
    }
    info["sha256"] = json!(hash);
    info["bytes"] = json!(data.len());
    let temp = h
        .socket
        .parent()
        .context("runtime folder")?
        .join(info.text("preview")?);
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let payload = Payload(temp);
    output.write_all(&data)?;
    q["candidate"] = info;
    Ok(payload)
}

fn capture(a: &Value, q: &mut Value) -> Result<()> {
    let frames = if let Some(range) = a.get("range") {
        ensure!(
            a.get("frames").is_none() && a.get("leadSamples").is_none(),
            "choose range or frames with optional leadSamples"
        );
        let [start, end]: [u64; 2] = serde_json::from_value(range.clone())?;
        ensure!(
            start < end && end < (1 << 53) && end - start <= LIMIT as u64,
            "expected half-open [first, end) in output samples"
        );
        q["range"] = range.clone();
        (end - start) as u32
    } else {
        let lead = a.int("leadSamples", 4096)?;
        ensure!(lead <= 48_000 * 60, "leadSamples exceeds 2880000");
        q["leadSamples"] = json!(lead);
        a.int("frames", 48000)?
    };
    ensure!(
        (1..=LIMIT).contains(&frames),
        "request 1–{LIMIT} audio frames"
    );
    q["frames"] = json!(frames);
    q["buses"] = json!(buses(a)?);
    q["events"] = events(a, frames)?;
    Ok(())
}

pub(super) fn dispatch(
    db: &Db,
    s: &Session,
    h: &Host,
    access: &str,
    name: &str,
    op: &str,
    a: &Value,
) -> Result<Value> {
    let listener = a.opt("listener").unwrap_or("camera");
    let mut q = json!({"attachment":a.text("attachment")?,"listener":listener});
    if op == "audio" {
        return h.request(op, &q);
    }
    s.require("execute")?;
    if let Some(saved) = store::receipt(&db.sql, &s.actor, name, store::request(a)?, a)? {
        return Ok(saved);
    }
    if access != "control" || !h.controls {
        return fault(
            "runtime_read_only",
            "Live sound experiments require an opted-in host, execute and a control attachment",
            json!({"instance":h.instance}),
        );
    }
    q["requestKey"] = json!(store::request_hash(a));
    let mut payload = None;
    if op == "audioCapture" {
        capture(a, &mut q)?;
    } else {
        let action = a.text("action")?;
        ensure!(
            action == "preview" || a.get("sampleBindings").is_none(),
            "sampleBindings requires a graph preview"
        );
        q["action"] = json!(action);
        match action {
            "preview" => {
                for field in ["asset", "graph", "revision", "sha256"] {
                    if a.get(field).is_some() {
                        a.text(field)?;
                    }
                }
                payload = Some(candidate(db, h, a, &mut q)?)
            }
            "restore" => q["preview"] = json!(id(a.text("preview")?)?),
            "play" => {
                let mut spec = a.clone();
                if let Some(cue) = a.opt("cue") {
                    ensure!(a.get("events").is_none(), "choose cue or events");
                    spec["events"] = json!([{"cue":cue}])
                }
                q["events"] = events(&spec, LIMIT)?;
                ensure!(
                    !q["events"].as_array().unwrap().is_empty(),
                    "choose cue or events"
                )
            }
            _ => bail!("choose preview, play or restore"),
        }
    }
    ensure!(
        serde_json::to_vec(&q)?.len() <= 4 * 1024 * 1024,
        "audio request over 4 MiB"
    );
    let request = store::event(
        &db.sql,
        &format!("{name}.request"),
        &s.actor,
        &json!({
            "instance":h.instance, "build":h.build, "session":s.id, "key":store::request(a)?,
            "revision":h.revision, "command":q
        }),
    )?;
    let mut output = match h.request(op, &q) {
        Ok(value) => value,
        Err(err) => {
            store::event(
                &db.sql,
                &format!("{name}.failed"),
                &s.actor,
                &json!({"request":request,"reason":err.to_string()}),
            )?;
            return Err(err);
        }
    };
    drop(payload);
    store::once(&db.sql, &s.actor, name, a, |sql| {
        if op == "audioCapture" && output.flag("available") {
            save(db, h, &mut output)?;
        }
        let audit = store::event(
            sql,
            name,
            &s.actor,
            &json!({"request":request,"instance":h.instance,"build":h.build,
            "revision":h.revision,"attachment":q["attachment"],"action":q["action"],
            "listener":listener,"buses":q["buses"],"available":output["available"],
            "source":output["preview"],"restored":output["restored"],
            "range":output["range"],"scheduled":output["scheduled"],
            "dropped":output["droppedRanges"],"artifact":output["artifact"]["id"]}),
        )?;
        output["audit"] = json!(audit);
        Ok(output)
    })
}

fn save(db: &Db, h: &Host, out: &mut Value) -> Result<()> {
    let rate = out.int("sampleRate", 0)?;
    ensure!(
        (8000..=192000).contains(&rate),
        "unsupported capture sample rate"
    );
    let n = out.int("frames", 0)?;
    ensure!((1..=LIMIT).contains(&n), "missing or oversized PCM capture");
    let raw = STANDARD.decode(out.text("pcm")?)?;
    out.as_object_mut().context("capture reply")?.remove("pcm");
    ensure!(raw.len() == n as usize * 8, "incomplete live PCM");
    let interval: [u64; 2] = serde_json::from_value(out["range"].clone())?;
    ensure!(
        interval[1].checked_sub(interval[0]) == Some(n as u64),
        "capture interval mismatch"
    );
    let (report, wav, visual) = measure::analyze(&raw, rate)?;
    let meta = json!({"source":"live Web Audio game mix","instance":h.instance,"build":h.build,
        "revision":h.revision,"rate":rate,"frames":n,"channels":2,"layout":"stereo",
        "listener":out["listener"],"buses":out["buses"],"tap":out["tap"],
        "range":out["range"],"requested":out["requested"],"preview":out["preview"],"stamps":out["stamps"],
        "scheduled":out["scheduled"],"meters":out["meters"],
        "droppedRanges":out["droppedRanges"],"sha256":pack::sha(&raw)});
    let mut f32 = meta.clone();
    f32["encoding"] = json!("IEEE float32 little-endian interleaved");
    out["floatArtifact"] =
        evidence::retain(db, &h.revision, "application/octet-stream", &raw, f32)?;
    let mut audible = meta.clone();
    audible["encoding"] = json!("PCM");
    audible["bits"] = json!(16);
    audible["floatSha256"] = audible["sha256"].take();
    audible["sha256"] = json!(pack::sha(&wav));
    out["artifact"] = evidence::retain(db, &h.revision, "audio/wav", &wav, audible)?;
    out["visual"] = evidence::retain(
        db,
        &h.revision,
        "image/png",
        &visual,
        json!({"source":"live waveform and spectrogram","capture":out["floatArtifact"]["id"],
            "sha256":pack::sha(&visual),"axes":report["axes"]}),
    )?;
    out["analysis"] = report;
    Ok(())
}
