//! Public capture bundles use the same sealed observations as view.diagnose.
//! Never substitute a replay for a live attachment.
use super::*;
use std::collections::BTreeSet;
const PASSES: &[&str] = &[
    "color",
    "ids",
    "depth",
    "deviceDepth",
    "normals",
    "albedo",
    "material",
    "materialIds",
    "direct",
    "indirect",
    "specular",
    "localRadiance",
    "shadow",
    "airVisibility",
    "cloud",
    "bounce",
    "emission",
    "fog",
    "velocity",
    "skin",
    "geomNormals",
    "tangents",
    "bitangents",
    "tangentSign",
    "uv",
    "uvChecker",
    "backfaces",
    "position",
    "roughness",
    "metallic",
    "ao",
    "matcap",
    "wireframe",
    "cost",
];
fn channels(a: &Value) -> Result<Vec<&str>> {
    if let Some(one) = a.opt("pass") {
        ensure!(a.get("passes").is_none(), "give pass or passes, not both");
        return Ok(PASSES.iter().copied().filter(|p| *p == one).collect());
    }
    let Some(v) = a.get("passes") else {
        return Ok(vec![]);
    };
    if v == "all" {
        return Ok(PASSES.to_vec());
    }
    let mut selected = Vec::new();
    let mut seen = BTreeSet::new();
    for item in v.as_array().context("passes must be an array or all")? {
        let k = match item.as_str().context("expected a pass name")? {
            "objectIds" => "ids",
            "shadows" => "shadow",
            name => name,
        };
        ensure!(seen.insert(k), "duplicate pass {k}");
        if k == "beauty" {
            continue;
        }
        ensure!(
            PASSES.contains(&k),
            "unsupported pass {k}. Choose beauty, objectIds, shadows or {}",
            PASSES.join(", ")
        );
        selected.push(k)
    }
    Ok(selected)
}
fn public(k: &str) -> &str {
    match k {
        "ids" => "objectIds",
        "shadow" => "shadows",
        v => v,
    }
}
pub(super) fn capture(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let passes = channels(a)?;
    let source = a.opt("source").unwrap_or("replay");
    let live = source == "live";
    ensure!(live || source == "replay", "source must be live or replay");
    if let Some(raw_backend) = a.get("backend") {
        let chosen = raw_backend
            .as_str()
            .context("backend must be auto, native or browser")?;
        ensure!(
            matches!(chosen, "auto" | "native" | "browser"),
            "unsupported preview backend {chosen}; choose auto, native or browser"
        );
        ensure!(
            !(live && chosen == "native"),
            "backend \"native\" cannot be used with source \"live\"; live captures read from an existing runtime attachment"
        );
    }
    let mut args =
        json!({"requestKey":format!("capture/{}",world::fingerprint(&(&s.id,store::request(a)?)))});
    let allowed: &[&str] = if live {
        &[
            "attachment",
            "hdrPoints",
            "frames",
            "duration",
            "durationMs",
            "fps",
            "audio",
            "buses",
            "format",
        ]
    } else {
        &[
            "revision",
            "build",
            "backend",
            "run",
            "recording",
            "camera",
            "tick",
            "profile",
            "warmup",
            "previewStops",
        ]
    };
    for (k, v) in a.as_object().unwrap() {
        if allowed.contains(&k.as_str()) {
            if !live && k == "camera" && v.is_string() {
                args["shot"] = v.clone();
            } else {
                args[k] = v.clone();
            }
        } else if !matches!(
            k.as_str(),
            "session" | "requestKey" | "pass" | "passes" | "source" | "backend"
        ) && !(k == "resolution" && !live)
        {
            if !live && matches!(k.as_str(), "frames" | "duration" | "fps" | "audio" | "format") {
                bail!(
                    "{k} cannot be combined with multi-pass diagnostic buffers; use pass (singular) with render.capture for video clips, or omit {k} for single-frame diagnostic buffers"
                );
            }
            bail!("{k} is not a {source} capture option")
        }
    }
    let mut result = if live {
        args["parts"] = json!(["camera"]);
        let r = crate::live::dispatch(db, s, "runtime.capture", &args)?;
        let mut out = json!({"source":source,"tick":r["stamp"]["tick"],"instance":r["instance"],"build":r["build"],"revision":r["artifact"]["revision"],"frameStamp":r["stamp"],"camera":r["camera"],"presentation":r["presentation"],"hdr":r["hdr"],"captures":{"beauty":r["artifact"]["id"]},"buffers":{},"unavailable":passes.iter().map(|p|public(p)).collect::<Vec<_>>()});
        for field in [
            "frames",
            "fps",
            "actualFps",
            "duration",
            "wallDurationMs",
            "format",
            "hasAudio",
            "audioUnavailable",
            "video",
            "videoPath",
            "audioPath",
            "audioAnalysis",
            "encoding",
            "thumbnails",
        ] {
            if let Some(v) = r.get(field)
                && !v.is_null()
            {
                out[field] = v.clone();
            }
        }
        if let Some(v) = r.get("audioArtifact")
            && !v.is_null()
        {
            out["audio"] = v.clone();
        }
        out
    } else {
        let [w, h]: [u32; 2] =
            serde_json::from_value(a.get("resolution").cloned().unwrap_or(json!([960, 540])))?;
        let rev = runner::resolve(db, s, a)?;
        args["revision"] = json!(rev);
        args["width"] = json!(w);
        args["height"] = json!(h);
        args["passes"] = json!(passes);
        let r = evidence::dispatch(db, s, "view.diagnose", &args)?;
        ensure!(
            r["verdict"] == "pass",
            "capture failed: {} (evidence {})",
            r.get("reason").or(r.get("error")).unwrap_or(&r["cause"]),
            r["evidence"]
        );
        let mut images = json!({"beauty":r["captures"].text("presented")?});
        let mut raw = json!({"sight":r["buffers"]["context"].text("sight")?});
        for k in passes {
            images[public(k)] = json!(r["captures"].text(&format!("context-{k}"))?);
            raw[public(k)] = json!(r["buffers"]["context"].text(k)?);
        }
        let mut out = json!({"source":source,"build":r["build"],"revision":rev,"tick":r["tick"],"frameStamp":r["frameStamp"],"camera":r["camera"],"previewStops":a["previewStops"],"depthRange":r["depthRange"],"evidence":r["evidence"],"captures":images,"buffers":raw,"unavailable":[]});
        for field in [
            "backend",
            "backendFallback",
            "runner",
            "warm",
            "loaded",
            "reloaded",
            "streamedCells",
            "notices",
        ] {
            if let Some(v) = r.get(field)
                && !v.is_null()
            {
                out[field] = v.clone();
            }
        }
        out
    };
    let beauty = result["captures"].text("beauty")?.to_owned();
    result["image"] = evidence::descriptor(db, &beauty)?;
    if let Some(thumbs) = result.get("thumbnails").cloned().filter(|v| v.is_array()) {
        result["thumbnails"] = thumbs;
    } else {
        result["thumbnails"] = json!([beauty]);
    }
    let doc = evidence::retain(
        db,
        result.text("revision")?,
        "application/json",
        &serde_json::to_vec(&result)?,
        json!({"operation":"render.capture.bundle"}),
    )?;
    result["manifest"] = doc["id"].clone();
    pictures(db, &mut result)?;
    store::once(&db.sql, &s.actor, "render.capture", a, |tx| {
        store::check_active(tx, s)?;
        Ok(result)
    })
}
/// Keep the passes of a traced still, in the form that `capture` gives those of
/// the real-time renderer.
pub(super) fn traced(db: &Db, rev: &str, layers: &Layers, passes: &[String], out: &mut Value) -> Result<()> {
    let about = json!({"operation":"render.capture","renderer":"path tracer","build":out["build"],"tick":out["tick"],"digest":out["digest"],
        "camera":out["camera"][0],"pathTrace":out["pathTrace"][0]["samples"]});
    let (mut captures, buffers) = layers.retain(db, rev, passes, &about)?;
    captures["beauty"] = out["image"]["id"].clone();
    out["captures"] = captures;
    out["buffers"] = buffers;
    let doc = json!({"source":"replay","renderer":"path tracer","build":out["build"],"revision":rev,"tick":out["tick"],"camera":out["camera"],
        "matrix":layers.matrix,"pathTrace":out["pathTrace"],"captures":out["captures"],"buffers":out["buffers"],
        "sampling":"Light is the mean over the pixel of all samples, before the noise filter. Everything else is one ray through the middle of the pixel, without a lens."});
    let doc = evidence::retain(db, rev, "application/json", &serde_json::to_vec(&doc)?, json!({"operation":"render.capture.bundle"}))?;
    out["manifest"] = doc["id"].clone();
    pictures(db, out)
}
/// Put the picture of every pass where a caller can open it. `previews` has
/// the beauty picture first and `paths` names them all.
fn pictures(db: &Db, result: &mut Value) -> Result<()> {
    let mut paths = json!({});
    for (name, id) in result["captures"].as_object().context("missing captures")? {
        let id = id.as_str().context("missing capture ID")?;
        let item = evidence::descriptor(db, id)?;
        let ext = if item["kind"] == "image/jpeg" { "jpg" } else { "png" };
        let dest = project::local(&db.root, &format!(".engine/previews/{id}.{ext}"))?;
        project::atomic(&dest, &evidence::bytes(db, &item)?)?;
        paths[name] = json!(dest);
    }
    let rest = paths.as_object().unwrap().iter().filter(|(k, _)| *k != "beauty").map(|(_, v)| v);
    result["previews"] = std::iter::once(&paths["beauty"]).chain(rest).cloned().collect();
    result["paths"] = paths;
    Ok(())
}
pub(super) fn export(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let item = evidence::descriptor(db, a.text("manifest")?)?;
    ensure!(
        item["metadata"]["operation"] == "render.capture.bundle",
        "expected a render.capture manifest"
    );
    let mut frame: Value = serde_json::from_slice(&evidence::bytes(db, &item)?)?;
    let path = a.text("path")?;
    let leaf = path.strip_prefix("./").unwrap_or(path);
    ensure!(
        !leaf.is_empty()
            && leaf.len() <= 80
            && leaf
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "use a single directory name such as ./diagnostics"
    );
    let dest = project::local(&db.root, &format!(".engine/captures/{leaf}"))?;
    let scratch = Scratch(project::local(
        &db.root,
        &format!(".engine/work/{}", store::token(&db.sql, "frame")?),
    )?);
    store::private_dir(&scratch.0)?;
    let mut files = vec!["frame.json".to_string()];
    let mut formats = json!({});
    let mut checksums = std::collections::BTreeMap::new();
    for (group, ext) in [("captures", "png"), ("buffers", "bin")] {
        for (name, id) in frame[group].as_object().context("missing capture group")? {
            let key = id.as_str().context("missing capture ID")?;
            let d = evidence::descriptor(db, key)?;
            // Several views may be drawn from one buffer.
            let file = if group == "buffers" {
                format!("{}.bin", d["metadata"].text("label")?)
            } else {
                format!("{name}.{ext}")
            };
            if !checksums.contains_key(&file) {
                let bytes = evidence::bytes(db, &d)?;
                checksums.insert(file.clone(), pack::sha(&bytes));
                fs::write(scratch.0.join(&file), bytes)?;
                files.push(file.clone());
            }
            formats[name][group] = json!({
                "file":file,"sha256":checksums[&file],"metadata":d["metadata"]
            });
        }
    }
    frame["files"] = formats;
    fs::write(
        scratch.0.join("frame.json"),
        serde_json::to_vec_pretty(&frame)?,
    )?;
    store::once(&db.sql, &s.actor, "render.export", a, |tx| {
        store::check_active(tx, s)?;
        ensure!(!dest.exists(), "choose a fresh capture directory");
        store::private_dir(dest.parent().unwrap())?;
        fs::rename(&scratch.0, &dest)?;
        Ok(json!({"path":dest,"files":files}))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_pass_comes_back_as_a_file_that_can_be_opened() {
        let root = std::env::temp_dir().join(format!("pe-passes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let mut service = crate::service::Service::local();
        service.state = root.join("state");
        let path = root.join("game");
        service.call("project.create", json!({"path":path,"template":"blank","id":"passes","key":"new"})).unwrap();
        let opened = service.call("session.open", json!({"project":path,"key":"open"})).unwrap();
        let (db, s) = service.connect(opened["session"].as_str().unwrap()).unwrap();
        let keep = |data: &[u8]| evidence::retain(&db, &s.head, "image/png", data, json!({})).unwrap()["id"].clone();
        let mut out = json!({"captures":{"beauty":keep(b"one"),"depth":keep(b"two")}});
        pictures(&db, &mut out).unwrap();
        let read = |v: &Value| fs::read(v.as_str().unwrap()).unwrap();
        assert_eq!((read(&out["previews"][0]), read(&out["previews"][1])), (b"one".to_vec(), b"two".to_vec()));
        assert_eq!(out["paths"]["depth"], out["previews"][1]);
        drop((db, service));
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn passes_are_unique_and_mapped_to_renderer_names() {
        assert_eq!(
            channels(&json!({"passes":["beauty","objectIds","shadows","depth"]})).unwrap(),
            ["ids", "shadow", "depth"]
        );
        for v in [
            json!(["ids", "objectIds"]),
            json!(["beauty", "beauty"]),
            json!(["typo"]),
            json!(17),
        ] {
            assert!(channels(&json!({"passes":v})).is_err());
        }
        let all = json!({"passes":"all"});
        assert_eq!(channels(&all).unwrap().len(), 34);
        assert_eq!(channels(&json!({"pass":"uvChecker"})).unwrap(), ["uvChecker"]);
        assert!(channels(&json!({"pass":"uv","passes":["uv"]})).is_err());
    }
}
