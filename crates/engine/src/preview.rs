//! One private preview worker per session. A request is always pinned to a
//! checked build. No development handles are ever installed in the player.
use crate::{
    error::Args,
    evidence, jobs, pack, project, runner,
    store::{self, Db, Session},
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    thread,
    time::{Duration, Instant},
};

mod frame;
mod trial;
struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

fn send(db: &Db, s: &Session, mut work: Value) -> Result<Value> {
    use crate::browser::ipc;
    db.sql.execute_batch(
        "CREATE TABLE IF NOT EXISTS preview_hosts(session TEXT PRIMARY KEY, channel TEXT NOT NULL)",
    )?;
    let closing = work["close"] == true;
    // A cold browser download must not hold the studio write transaction.
    let mut command = if closing { None } else { Some(crate::browser::command()?) };
    let tx = store::transaction(&db.sql)?;
    if !closing {
        store::check_active(&tx, s)?;
    }
    let previous: Option<String> = tx
        .query_row(
            "select channel from preview_hosts where session=?",
            [&s.id],
            |r| r.get(0),
        )
        .optional()?;
    let connect = |key: &str| ipc::Stream::connect(ipc::directory(key).join("gpu"));
    let (key, mut socket) = if let Some((key, socket)) =
        previous.and_then(|key| connect(&key).ok().map(|x| (key, x)))
    {
        (key, socket)
    } else {
        if closing {
            tx.execute("delete from preview_hosts where session=?", [&s.id])?;
            tx.commit()?;
            return Ok(json!({"closed":false}));
        }
        let key = store::token(&tx, "preview")?;
        let dir = ipc::directory(&key);
        store::private_dir(&dir)?;
        let mut startup = Scratch(dir.clone());
        let mut child = command.as_mut().context("Preview launch unavailable")?
            .arg(pack::root().canonicalize()?.join("tools/preview.mjs"))
            .arg(&dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("Could not launch preview. Check browser verify")?;
        let start = Instant::now();
        let socket = loop {
            if let Ok(x) = connect(&key) {
                break x;
            }
            if child.try_wait()?.is_some() {
                bail!("Preview worker failed to start. Check Node and tools/preview.mjs")
            }
            if start.elapsed() > Duration::from_secs(6) {
                let _ = child.kill();
                let _ = child.wait();
                bail!("Preview worker startup timeout")
            }
            thread::sleep(Duration::from_millis(25));
        };
        startup.0.clear(); // Worker now owns its socket directory.
        thread::spawn(move || {
            let _ = child.wait();
        });
        tx.execute(
            "insert or replace into preview_hosts values(?,?)",
            params![s.id, key],
        )?;
        (key, socket)
    };
    if closing {
        tx.execute("delete from preview_hosts where session=?", [&s.id])?;
    }
    tx.commit()?;
    socket.set_read_timeout(Some(Duration::from_secs(240)))?;
    socket.set_write_timeout(Some(Duration::from_secs(10)))?;
    work["channel"] = json!(key);
    writeln!(&mut socket, "{}", work)?;
    if work["detach"] == true {
        return Ok(json!({"closed":true}));
    }
    let mut line = String::new();
    BufReader::new(socket.take(512 * 1024)).read_line(&mut line)?;
    let result: Value =
        serde_json::from_str(&line).context("Preview host interrupted. Retry the same request.")?;
    if let Some(e) = result.opt("error") {
        bail!("Preview failed: {e}")
    }
    Ok(result)
}

pub(crate) fn build(db: &Db, s: &Session, a: &Value, rev: &str) -> Result<String> {
    if let Some(b) = a.opt("build") {
        return Ok(b.into());
    }
    let key = format!(
        "preview/{}",
        world::fingerprint(&(&s.id, rev, store::request(a)?))
    );
    let plan = jobs::dispatch(db, s, "build.plan", &json!({"revision":rev}))?;
    let cached:Option<String>=db.sql.query_row(
        "select b.id from builds b join build_seals x on x.id=b.id where b.revision=? and json_extract(x.inputs,'$.fingerprint')=? limit 1",
        params![rev,plan.text("fingerprint")?],|r|r.get(0)).optional()?;
    if let Some(id) = cached {
        return Ok(id);
    }
    let job = jobs::dispatch(
        db,
        s,
        "build.create",
        &json!({"revision":rev,"requestKey":key}),
    )?;
    let result = jobs::dispatch(
        db,
        s,
        "job.wait",
        &json!({"job":job["id"],"timeoutMs":180000}),
    )?;
    ensure!(
        result["state"] == "succeeded",
        "Preview build did not complete. Inspect job.status for {}. {}",
        job["id"],
        result["error"]
    );
    Ok(result.text("build")?.into())
}

fn pass_code(name: &str) -> Result<(&'static str, u32)> {
    Ok(match name {
        "beauty" => ("beauty", 0),
        "direct" => ("direct", 1),
        "indirect" => ("indirect", 2),
        "specular" => ("specular", 3),
        "normals" => ("normals", 5),
        "shadow" | "shadows" => ("shadows", 6),
        "albedo" => ("albedo", 7),
        "bounce" => ("bounce", 8),
        "emission" => ("emission", 10),
        "fog" => ("fog", 13),
        "material" => ("material", 15),
        "localRadiance" => ("localRadiance", 17),
        "airVisibility" => ("airVisibility", 18),
        "skin" => ("skin", 19),
        "cloud" => ("cloud", 25),
        other => bail!(
            "unsupported preview pass {other}. Choose beauty, direct, indirect, specular, normals, shadows, albedo, bounce, emission, fog, material, localRadiance, airVisibility, cloud or skin"
        ),
    })
}

fn clip_frames(a: &Value, fps: u32) -> Result<u32> {
    if let Some(duration) = a.get("duration") {
        ensure!(a.get("frames").is_none(), "choose frames or duration");
        let seconds = duration
            .as_f64()
            .filter(|v| v.is_finite() && *v > 0.0 && *v <= 60.0)
            .context("duration must be a number of seconds in (0, 60]")?;
        let frames = (seconds * f64::from(fps)).round() as u32;
        ensure!(
            (2..=600).contains(&frames),
            "duration must span 2..600 frames at the chosen fps"
        );
        return Ok(frames);
    }
    let frames = a.int("frames", 1)?;
    ensure!((1..=600).contains(&frames), "frames must be 1..600");
    Ok(frames)
}

fn retain(
    db: &Db,
    rev: &str,
    dir: &Path,
    file: &str,
    kind: &str,
    meta: &Value,
) -> Result<(Value, PathBuf)> {
    let path = project::local(dir, file)?;
    ensure!(
        fs::metadata(&path)?.len() <= 64 * 1024 * 1024,
        "Capture exceeds 64 MiB. Use fewer frames or a smaller resolution"
    );
    let data = fs::read(path)?;
    let item = evidence::retain(db, rev, kind, &data, meta.clone())?;
    let ext = match kind {
        "image/png" => "png",
        "video/webm" => "webm",
        "video/mp4" => "mp4",
        "audio/wav" => "wav",
        _ => "bin",
    };
    let dest = project::local(
        &db.root,
        &format!(".engine/previews/{}.{}", item.text("id")?, ext),
    )?;
    project::atomic(&dest, &data)?;
    Ok((item, dest))
}

pub fn release(db: &Db, s: &Session) {
    // The session is already closed. Avoid waiting on GPU work during shutdown.
    if db
        .sql
        .query_row(
            "select 1 from preview_hosts where session=?",
            [&s.id],
            |_| Ok(()),
        )
        .is_ok()
    {
        let _ = send(db, s, json!({"close":true,"detach":true}));
    }
}

pub fn dispatch(db: &Db, s: &Session, op: &str, a: &Value) -> Result<Value> {
    if op == "render.close" {
        return send(db, s, json!({"close":true}));
    }
    s.require("read")?;
    if let Some(r) = store::receipt(&db.sql, &s.actor, op, store::request(a)?, a)? {
        return Ok(r);
    }
    if op == "render.export" {
        return frame::export(db, s, a);
    }
    if op == "render.capture"
        && [
            "passes",
            "source",
            "attachment",
            "run",
            "hdrPoints",
            "previewStops",
        ]
        .iter()
        .any(|k| a.get(k).is_some())
    {
        return frame::capture(db, s, a);
    }
    let started = Instant::now();
    let [w, h]: [u32; 2] =
        serde_json::from_value(a.get("resolution").cloned().unwrap_or(json!([1280, 720])))?;
    ensure!(
        (64..=3840).contains(&w) && (64..=2160).contains(&h),
        "resolution must be [width,height] up to 3840x2160"
    );
    let sweep = op == "render.sweep";
    if sweep {
        trial::validate(a, w, h)?
    }
    let profile = a.opt("profile").unwrap_or("standard");
    ensure!(
        matches!(profile, "standard" | "compact"),
        "expected standard or compact"
    );
    let tick = a.int("tick", 0)?;
    let warmup = a.int("warmup", if sweep { 1 } else { 16 })?;
    let fps = a.int("fps", 24)?;
    ensure!(
        warmup <= 96 && (1..=60).contains(&fps),
        "warmup 0..96, fps 1..60"
    );
    let frames = clip_frames(a, fps)?;
    let audio = match a.get("audio") {
        Some(v) => v.as_bool().context("audio must be a boolean")?,
        None => false,
    };
    let format = match a.get("format") {
        Some(v) => {
            let fmt = v.as_str().context("format must be webm or mp4")?;
            ensure!(matches!(fmt, "webm" | "mp4"), "choose webm or mp4");
            Some(fmt)
        }
        None => None,
    };
    let (pass_name, pass_debug) = match a.get("pass") {
        Some(v) => pass_code(v.as_str().context("pass must be a string")?)?,
        None => ("beauty", 0),
    };
    if sweep {
        ensure!(
            frames == 1 && !audio && format.is_none() && pass_debug == 0,
            "render.sweep captures still beauty tiles, not clips or audio"
        );
    }
    if audio {
        ensure!(
            frames > 1,
            "audio requires a multi-frame clip (set frames > 1 or duration)"
        );
    }
    if format.is_some() {
        ensure!(
            frames > 1,
            "video format requires a multi-frame clip (set frames > 1 or duration)"
        );
    }
    let clip_format = format.unwrap_or("webm");
    if frames > 1 && clip_format == "mp4" {
        ensure!(
            w % 2 == 0 && h % 2 == 0,
            "mp4 clips require even width and height"
        );
    }
    let audio_samples = (u64::from(frames) * 48000 + u64::from(fps) / 2) / u64::from(fps);
    ensure!(
        tick.saturating_add(((frames - 1) * 60 + fps / 2) / fps) <= world::MAX_TICKS as u32
            && u64::from(w) * u64::from(h) * u64::from(frames) <= 300_000_000,
        "preview tick or clip pixel budget exceeded"
    );
    if let Some(rec) = a.get("recording") {
        ensure!(
            rec.int("ticks", 0)? >= tick + ((frames - 1) * 60 + fps / 2) / fps,
            "requested clip exceeds recording"
        );
    }
    let views = a.get("views").cloned().unwrap_or(json!([a["camera"]]));
    let count = views.as_array().context("views must be an array")?.len();
    ensure!(
        (1..=8).contains(&count)
            && !(a.get("views").is_some() && a.get("camera").is_some())
            && (frames == 1 || count == 1),
        "choose one camera or 1..8 still views"
    );
    ensure!(
        u64::from(w) * u64::from(h) * count as u64 <= 16_000_000,
        "contact sheet exceeds 16 megapixels"
    );
    let rev = runner::resolve(db, s, a)?;
    let build = build(db, s, a, &rev)?;
    let dir = jobs::locate(db, &build)?;
    let seal = pack::sha(&fs::read(dir.join("manifest.json"))?);
    let scratch = Scratch(project::local(
        &db.root,
        &format!(".engine/work/{}", store::token(&db.sql, "preview")?),
    )?);
    store::private_dir(&scratch.0)?;
    let candidate = trial::prepare(db, &rev, &build, &scratch.0, a)?;
    let setup = started.elapsed().as_millis() as u64;
    let mut meta = send(
        db,
        s,
        json!({"build":build,"seal":seal,"dir":dir,"work":scratch.0,"width":w,"height":h,
       "series":a["series"],"columns":a["columns"],"ranges":a["gpuRanges"],"measureDraw":a["measureDraw"],"extensionQueries":a["extensionQueries"],"candidate":candidate,"compact":profile=="compact",
       "jitter":a.get("jitter").and_then(Value::as_bool).unwrap_or(!sweep),
       "views":views,"tick":tick,"warmup":warmup,"recording":a["recording"],"frames":frames,"fps":fps,
       "audio":audio,"audioSamples":if audio{audio_samples}else{0},"debug":pass_debug,
       "debugDraw":!sweep&&a.get("debugDraw").and_then(Value::as_bool).unwrap_or(false)}),
    )?;
    meta["camera"] = meta["lenses"].clone();
    meta["profile"] = json!({"mode":"preview","warmup":warmup,"quality":profile});
    meta["operation"] = json!(op);
    if a.get("pass").is_some() {
        meta["pass"] = json!(pass_name);
    }
    if !sweep && a.get("debugDraw").and_then(Value::as_bool).unwrap_or(false) {
        // Mark the image so it is never mistaken for a clean frame.
        meta["debugDraw"] = json!(true);
    }
    if !candidate.is_null() {
        meta["candidate"] = candidate.clone()
    }
    meta["revision"] = json!(rev);
    meta["build"] = json!(build);
    meta["setupMs"] = json!(setup);
    meta["elapsedMs"] = json!(started.elapsed().as_millis() as u64);
    let mut header = meta.clone();
    if sweep {
        // Pin the controls at capture time. A client-supplied tile summary
        // cannot relabel an artifact from another quality, device or clock.
        let conditions=json!({"profile":meta["profile"],"exposure":meta["exposure"],
            "device":meta["device"],"browser":meta["browser"],"jitter":meta["jitter"],
            "resolution":meta["resolution"]});
        let rows = meta["tiles"]
            .as_array_mut()
            .context("missing sample frames")?;
        ensure!(rows.len() <= 36, "too many sample frames");
        for (i, row) in rows.iter_mut().enumerate() {
            let data = fs::read(scratch.0.join(format!("tile-{i}.png")))?;
            ensure!(
                pack::sha(&data) == row["sha256"],
                "sample checksum mismatch"
            );
            if let Some(selection) = a.get("measureDraw") {
                let sample = &row["coverage"];
                ensure!(sample["plugin"] == selection["plugin"]
                    && sample["pass"] == selection["pass"]
                    && sample["frame"] == row["frame"]
                    && sample["tick"] == row["tick"]
                    && sample["size"] == json!([row["internal"][0],row["internal"][1]]), "mismatched coverage sample");
                let mask = fs::read(scratch.0.join(format!("coverage-{i}.png")))?;
                ensure!(pack::sha(&mask)==sample["sha256"], "coverage image checksum mismatch");
                let saved=evidence::retain(db,&rev,"image/png",&mask,json!({
                    "operation":"render.sweep.coverage","build":build,"candidate":candidate["id"],
                    "index":i,"capture":conditions,"sample":sample,"color":row["sha256"]
                }))?;
                row["coverage"]["image"]=saved["id"].clone();
            }
            let retained = evidence::retain(
                db,
                &rev,
                "image/png",
                &data,
                json!({"operation":op,"build":build,"candidate":candidate["id"],"index":i,"sample":row,"quality":profile,"capture":conditions}),
            )?;
            row["image"] = retained["id"].clone();
        }
        header.as_object_mut().unwrap().remove("tiles");
        header["images"] = json!(rows.iter().map(|r| &r["image"]).collect::<Vec<_>>());
    }
    let (image, path) = retain(db, &rev, &scratch.0, "image.png", "image/png", &header)?;
    let mut out = meta.clone();
    out["previews"] = json!([path]);
    out["image"] = image;
    let small = fs::read(scratch.0.join("thumb.jpg"))?;
    ensure!(small.len() <= 262144, "oversized preview");
    let artifact = evidence::retain(
        db,
        &rev,
        "image/jpeg",
        &small,
        json!({"previewOf":out["image"]["id"]}),
    )?;
    out["thumbnails"] = json!([artifact["id"]]);
    if frames > 1 {
        let clip_file = format!("delivery.{clip_format}");
        let clip_dest = scratch.0.join(&clip_file);
        if audio {
            let wav_bytes = fs::read(scratch.0.join("mix.wav"))
                .context("preview worker did not produce mix.wav")?;
            crate::cinema::validate_wav(&wav_bytes, audio_samples)?;
            let audio_meta = json!({
                "operation": op,
                "build": build,
                "revision": rev,
                "tick": tick,
                "frames": frames,
                "fps": fps,
                "rate": 48000,
                "channels": 2,
                "samples": audio_samples,
                "report": meta["audioReport"]
            });
            let (audio_item, audio_path) =
                retain(db, &rev, &scratch.0, "mix.wav", "audio/wav", &audio_meta)?;
            out["audio"] = audio_item;
            out["audioPath"] = json!(audio_path);
        }
        let mut encoding = crate::cinema::encode_clip(
            db,
            &crate::cinema::ClipSpec {
                input_dir: &scratch.0,
                format: clip_format,
                adapter: None,
                width: w,
                height: h,
                source_width: w,
                source_height: h,
                frames: frames as usize,
                start: 0,
                fps: [fps, 1],
                audio_samples: audio.then_some(audio_samples),
            },
            &clip_dest,
            || store::check_active(&db.sql, s),
        )?;
        encoding["codec"] = encoding["video"].clone();
        out["encoding"] = encoding.clone();
        out["format"] = json!(clip_format);
        out["hasAudio"] = json!(audio);
        out["duration"] = json!(f64::from(frames) / f64::from(fps));
        out["elapsedMs"] = json!(started.elapsed().as_millis() as u64);
        meta["encoding"] = encoding;
        meta["format"] = json!(clip_format);
        meta["hasAudio"] = json!(audio);
        let mime = if clip_format == "mp4" {
            "video/mp4"
        } else {
            "video/webm"
        };
        let (video, path) = retain(db, &rev, &scratch.0, &clip_file, mime, &meta)?;
        out["video"] = video;
        out["videoPath"] = json!(path);
    }
    store::once(&db.sql, &s.actor, op, a, |tx| {
        store::check_active(tx, s)?;
        Ok(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_frames_and_passes_validate_cleanly() {
        assert_eq!(clip_frames(&json!({}), 24).unwrap(), 1);
        assert_eq!(clip_frames(&json!({"frames": 48}), 24).unwrap(), 48);
        assert_eq!(clip_frames(&json!({"duration": 2.0}), 24).unwrap(), 48);
        assert!(clip_frames(&json!({"frames": 10, "duration": 1.0}), 24).is_err());
        assert!(clip_frames(&json!({"duration": 0.0}), 24).is_err());
        assert!(clip_frames(&json!({"duration": 61.0}), 24).is_err());
        assert!(clip_frames(&json!({"duration": 0.01}), 24).is_err());
        assert_eq!(pass_code("beauty").unwrap(), ("beauty", 0));
        assert_eq!(pass_code("normals").unwrap(), ("normals", 5));
        assert_eq!(pass_code("shadow").unwrap(), ("shadows", 6));
        assert_eq!(pass_code("shadows").unwrap(), ("shadows", 6));
        assert_eq!(pass_code("indirect").unwrap(), ("indirect", 2));
        assert!(pass_code("unknown").is_err());
    }
}
