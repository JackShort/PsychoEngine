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
    let ext = if kind == "image/png" { "png" } else { "webm" };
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
    let frames = a.int("frames", 1)?;
    let fps = a.int("fps", 24)?;
    ensure!(
        warmup <= 96 && (1..=60).contains(&fps) && (1..=600).contains(&frames),
        "warmup 0..96, fps 1..60, frames 1..600"
    );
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
       "views":views,"tick":tick,"warmup":warmup,"recording":a["recording"],"frames":frames,"fps":fps}),
    )?;
    meta["camera"] = meta["lenses"].clone();
    meta["profile"] = json!({"mode":"preview","warmup":warmup,"quality":profile});
    meta["operation"] = json!(op);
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
        let (video, path) = retain(db, &rev, &scratch.0, "delivery.webm", "video/webm", &meta)?;
        out["video"] = video;
        out["videoPath"] = json!(path);
    }
    store::once(&db.sql, &s.actor, op, a, |tx| {
        store::check_active(tx, s)?;
        Ok(out)
    })
}
