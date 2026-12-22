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
    io::{self, BufRead, BufReader, Read, Write},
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

/// A capture may run for as long as it keeps getting somewhere. The worker
/// writes every second while it lives, so silence means it hung. `stall` bounds
/// one step inside its page, such as a draw, a file or a slice of replay.
struct Patience {
    silence: Duration,
    stall: Duration,
}
const PATIENCE: Patience = Patience {
    silence: Duration::from_secs(60),
    stall: Duration::from_secs(240),
};
/// Hears what a capture is doing, about once a second. An error stops it.
type Watch<'a> = &'a mut dyn FnMut(&Value) -> Result<()>;

fn place(progress: &Value) -> String {
    let phase = progress.opt("phase").unwrap_or("load");
    match (progress["completed"].as_u64(), progress["total"].as_u64()) {
        (Some(done), Some(total)) => format!("{phase}, {done} of {total}"),
        _ => phase.into(),
    }
}
/// Read progress lines up to the result. Returning early drops the socket,
/// which tells the worker to stop. `lost` is set when the worker is gone.
fn follow(socket: impl Read, patience: &Patience, lost: &mut bool, watch: Watch) -> Result<Value> {
    let mut lines = BufReader::new(socket);
    let mut line = String::new();
    let mut progress = json!({"phase":"load"});
    let mut steps = 0;
    let mut moved = Instant::now();
    loop {
        line.clear();
        match lines.by_ref().take(512 * 1024).read_line(&mut line) {
            Ok(_) if line.ends_with('\n') => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                *lost = true;
                bail!(
                    "Preview worker stopped responding ({}). Retry the same request.",
                    place(&progress)
                )
            }
            // End of file, a reset connection or a cut line.
            _ => {
                *lost = true;
                bail!(
                    "Preview worker stopped ({}). Retry the same request.",
                    place(&progress)
                )
            }
        }
        let message: Value = serde_json::from_str(&line)
            .context("Preview host interrupted. Retry the same request.")?;
        let Some(count) = message["steps"].as_u64() else {
            if let Some(e) = message.opt("error") {
                bail!("Preview failed: {e}")
            }
            return Ok(message);
        };
        progress = message["progress"].clone();
        if count != steps {
            steps = count;
            moved = Instant::now();
        }
        ensure!(
            moved.elapsed() < patience.stall,
            "Preview made no progress for {} seconds ({}). Try fewer frames or a smaller resolution.",
            patience.stall.as_secs(),
            place(&progress)
        );
        watch(&progress)?;
    }
}

fn send(db: &Db, s: &Session, mut work: Value, watch: Watch) -> Result<Value> {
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
            .arg(crate::project::canonical(pack::root())?.join("tools/preview.mjs"))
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
    socket.set_read_timeout(Some(PATIENCE.silence))?;
    socket.set_write_timeout(Some(Duration::from_secs(10)))?;
    work["channel"] = json!(key);
    writeln!(&mut socket, "{}", work)?;
    if work["detach"] == true {
        return Ok(json!({"closed":true}));
    }
    let mut lost = false;
    let result = follow(socket, &PATIENCE, &mut lost, watch);
    if lost {
        // The next request starts a fresh worker instead of finding this one.
        db.sql.execute(
            "delete from preview_hosts where session=? and channel=?",
            params![s.id, key],
        )?;
    }
    result
}

/// A recording for the page. Its commands go as text, because `integrity` covers
/// 1.0 versus 1 and JavaScript would write both as 1.
fn replay(recording: &Value) -> Result<Value> {
    if recording.is_null() {
        return Ok(Value::Null);
    }
    let r: world::Recording =
        serde_json::from_value(recording.clone()).context("invalid pinned input recording")?;
    let r = r.as_written();
    let mut out = json!(r);
    if r.epochs.is_empty() {
        let text = r.inputs.iter().map(serde_json::to_string);
        out["inputs"] = json!(text.collect::<std::result::Result<Vec<_>, _>>()?);
    }
    Ok(out)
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
        let _ = send(db, s, json!({"close":true,"detach":true}), &mut |_| Ok(()));
    }
}

struct Settings {
    size: [u32; 2],
    sweep: bool,
    profile: String,
    tick: u32,
    warmup: u32,
    fps: u32,
    frames: u32,
    audio: bool,
    audio_samples: u64,
    clip_format: String,
    pass: (&'static str, u32),
    views: Value,
}
impl Settings {
    fn read(op: &str, a: &Value) -> Result<Self> {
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
        Ok(Self {
            size: [w, h],
            sweep,
            profile: profile.into(),
            tick,
            warmup,
            fps,
            frames,
            audio,
            audio_samples,
            clip_format: clip_format.into(),
            pass: (pass_name, pass_debug),
            views,
        })
    }
}

pub fn dispatch(db: &Db, s: &Session, op: &str, a: &Value) -> Result<Value> {
    if op == "render.close" {
        return send(db, s, json!({"close":true}), &mut |_| Ok(()));
    }
    s.require("read")?;
    if let Some(r) = store::receipt(&db.sql, &s.actor, op, store::request(a)?, a)? {
        return Ok(r);
    }
    if op == "render.export" {
        return frame::export(db, s, a);
    }
    let background = a.flag("background");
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
        ensure!(
            !background,
            "background applies to stills and clips replayed from a build"
        );
        return frame::capture(db, s, a);
    }
    if background {
        // Check the request and seal its build now, so the job only captures.
        Settings::read(op, a)?;
        let rev = runner::resolve(db, s, a)?;
        let mut request = a.clone();
        request["build"] = json!(build(db, s, a, &rev)?);
        request["revision"] = json!(rev);
        return jobs::submit_capture(db, s, a, &rev, request);
    }
    let out = produce(db, s, op, a, &mut |_| store::check_active(&db.sql, s))?;
    store::once(&db.sql, &s.actor, op, a, |tx| {
        store::check_active(tx, s)?;
        Ok(out)
    })
}

/// Job entry point. The caller publishes the result with the job's lease.
pub(crate) fn background(db: &Db, s: &Session, request: &Value, watch: Watch) -> Result<Value> {
    produce(db, s, "render.capture", request, watch)
}

fn produce(db: &Db, s: &Session, op: &str, a: &Value, watch: Watch) -> Result<Value> {
    let started = Instant::now();
    let Settings {
        size: [w, h],
        sweep,
        profile,
        tick,
        warmup,
        fps,
        frames,
        audio,
        audio_samples,
        clip_format,
        pass: (pass_name, pass_debug),
        views,
    } = Settings::read(op, a)?;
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
       "views":views,"tick":tick,"warmup":warmup,"recording":replay(&a["recording"])?,"frames":frames,"fps":fps,
       "audio":audio,"audioSamples":if audio{audio_samples}else{0},"debug":pass_debug,
       "debugDraw":!sweep&&a.get("debugDraw").and_then(Value::as_bool).unwrap_or(false)}),
        watch,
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
        let encoding_now = json!({"phase":"encode","completed":frames,"total":frames});
        watch(&encoding_now)?;
        let (mut most, mut moved) = (0, Instant::now());
        let mut encoding = crate::cinema::encode_clip(
            db,
            &crate::cinema::ClipSpec {
                input_dir: &scratch.0,
                format: &clip_format,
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
            &mut |bytes| {
                if bytes > most {
                    most = bytes;
                    moved = Instant::now();
                }
                ensure!(
                    moved.elapsed() < PATIENCE.stall,
                    "Video encoder wrote nothing for {} seconds. Retry the same request.",
                    PATIENCE.stall.as_secs()
                );
                watch(&encoding_now)
            },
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
    Ok(out)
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

    /// Lines arrive after a delay each. The end of the list is a closed socket.
    struct Script(Vec<(u64, &'static str)>, Vec<u8>);
    impl Read for Script {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            if self.1.is_empty() {
                if self.0.is_empty() {
                    return Ok(0);
                }
                let (ms, line) = self.0.remove(0);
                thread::sleep(Duration::from_millis(ms));
                if line.is_empty() {
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                self.1 = format!("{line}\n").into_bytes();
            }
            let n = out.len().min(self.1.len());
            out[..n].copy_from_slice(&self.1[..n]);
            self.1.drain(..n);
            Ok(n)
        }
    }

    #[test]
    fn a_capture_lasts_while_it_advances_and_fails_once_it_stops() {
        let patience = Patience {
            silence: Duration::from_secs(1),
            stall: Duration::from_millis(90),
        };
        let run = |rows: Vec<(u64, &'static str)>, stop: u64| {
            let (mut lost, mut heard) = (false, vec![]);
            let result = follow(Script(rows, vec![]), &patience, &mut lost, &mut |p| {
                heard.push(place(p));
                ensure!(p["completed"] != stop, "cancelled");
                Ok(())
            });
            (result.map_err(|e| e.to_string()), lost, heard)
        };
        let one = r#"{"steps":1,"progress":{"phase":"replay"}}"#;
        let two = r#"{"steps":2,"progress":{"phase":"frames","completed":1,"total":9}}"#;
        let three = r#"{"steps":3,"progress":{"phase":"frames","completed":2,"total":9}}"#;
        let four = r#"{"steps":4,"progress":{"phase":"audio"}}"#;
        let done = r#"{"frames":9}"#;
        // Far longer than the stall limit in all, but every step is short.
        let (result, lost, heard) = run(
            vec![(40, one), (40, two), (40, three), (40, four), (40, done)],
            0,
        );
        assert_eq!(result.unwrap(), json!({"frames":9}));
        assert_eq!(
            heard,
            ["replay", "frames, 1 of 9", "frames, 2 of 9", "audio"]
        );
        assert!(!lost);
        // Alive but stuck on one step, then silent, then gone.
        let (result, lost, _) = run(vec![(0, two), (60, two), (60, two), (0, done)], 0);
        assert!(result.unwrap_err().contains("no progress") && !lost);
        for ending in [vec![(0, two), (0, "")], vec![(0, two)]] {
            let (result, lost, _) = run(ending, 0);
            assert!(result.unwrap_err().contains("frames, 1 of 9") && lost);
        }
        let (result, lost, heard) = run(vec![(0, two), (0, three), (0, done)], 2);
        assert_eq!(
            (result.unwrap_err().as_str(), lost, heard.len()),
            ("cancelled", false, 2)
        );
        assert!(
            run(vec![(0, r#"{"error":"No WebGPU"}"#)], 0)
                .0
                .unwrap_err()
                .contains("No WebGPU")
        );
    }
}
