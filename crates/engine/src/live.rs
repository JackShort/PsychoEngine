//! One development host per running game, with persistent, session-scoped
//! observation handles. Distribution bundles never include this module's JS.
mod build;
mod draft;
pub use build::Snapshot;
pub(crate) use draft::Parts;
use crate::{
    error::{Args, fault, id},
    evidence, jobs, pack, project,
    store::{self, Db, Session},
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use ::image::codecs::jpeg::JpegEncoder;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

mod audio;
mod update;

const JOURNAL: &str = r#"
CREATE TABLE IF NOT EXISTS development_games(
    id TEXT PRIMARY KEY, actor TEXT NOT NULL, owner TEXT NOT NULL REFERENCES sessions(id),
    build TEXT NOT NULL, revision TEXT NOT NULL REFERENCES revisions(id),
    address TEXT NOT NULL, channel TEXT NOT NULL, controls INTEGER NOT NULL, state TEXT NOT NULL,
    created INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS development_links(
    id TEXT PRIMARY KEY, game TEXT NOT NULL REFERENCES development_games(id),
    client TEXT NOT NULL REFERENCES sessions(id), access TEXT NOT NULL,
    watching TEXT, closed INTEGER
);
CREATE TABLE IF NOT EXISTS development_checks(
    game TEXT NOT NULL REFERENCES development_games(id), build TEXT NOT NULL,
    PRIMARY KEY(game,build)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS development_drafts(
    id TEXT PRIMARY KEY, revision TEXT NOT NULL, base TEXT NOT NULL, seal TEXT NOT NULL, created INTEGER NOT NULL
);
"#;
struct Host {
    instance: String,
    owner: String,
    build: String,
    revision: String,
    socket: PathBuf,
    channel: String,
    controls: bool,
    state: String,
}
impl Host {
    fn get(db: &Db, s: &Session, instance: &str) -> Result<Self> {
        let row=db.sql.query_row("select id,owner,build,revision,address,channel,controls,state from development_games where id=? and actor=?",
            params![id(instance)?,s.actor],|r|Ok(Self{instance:r.get(0)?,owner:r.get(1)?,build:r.get(2)?,revision:r.get(3)?,
             socket:PathBuf::from(r.get::<_,String>(4)?),channel:r.get(5)?,controls:r.get(6)?,state:r.get(7)?})).optional()?;
        let Some(row) = row else {
            return fault(
                "runtime_unknown",
                "Discover your development games with runtime.list",
                json!({}),
            );
        };
        Ok(row)
    }
    fn info(&self) -> Value {
        json!({"instance":self.instance,"build":self.build,"revision":self.revision,
        "controls":self.controls,"state":self.state,"development":true})
    }
    fn request(&self, op: &str, a: &Value) -> Result<Value> {
        let mut stream = crate::browser::ipc::Stream::connect(&self.socket)
            .context("Development host is unavailable. Check runtime.list")?;
        stream.set_write_timeout(Some(Duration::from_secs(4)))?;
        stream.set_read_timeout(Some(Duration::from_secs(if op == "status" {
            3
        } else if matches!(op, "captureClip" | "capture" | "selection" | "graphics") {
            90
        } else {
            20
        })))?;
        let msg = serde_json::to_vec(&json!({"op":op,"args":a,"token":self.channel}))?;
        ensure!(
            msg.len() < 16 * 1024 * 1024,
            "development request exceeds 16 MiB"
        );
        stream.write_all(&msg)?;
        stream.write_all(b"\n")?;
        let mut bytes = vec![];
        let cap = if matches!(op, "capture" | "selection") {
            128 * 1024 * 1024
        } else {
            64 * 1024 * 1024
        };
        // The host finishes each response with LF. A page reload or a loaded
        // process can delay socket shutdown even when the full reply is here.
        if let Err(e) = BufReader::new(stream.take(cap + 1)).read_until(b'\n', &mut bytes) {
            if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) {
                return fault("runtime_timeout", "Development host did not respond within the observation window. Check runtime.list or retry with the same request key.", json!({"instance":self.instance,"request":op}));
            }
            return Err(e.into());
        }
        ensure!(
            bytes.len() as u64 <= cap,
            "observation exceeds buffer, narrow parts or use pagination"
        );
        let mut res: Value =
            serde_json::from_slice(&bytes).context("Incomplete development observation")?;
        if !res.flag("ok") {
            return fault(
                "runtime_observation",
                res.opt("error").unwrap_or("Game observation failed"),
                json!({"instance":self.instance}),
            );
        }
        ensure!(
            res["instance"] == self.instance && res["build"] == self.build,
            "live instance identity mismatch"
        );
        let mut data = res["result"].take();
        data["instance"] = json!(self.instance);
        data["build"] = json!(self.build);
        data["revision"] = json!(self.revision);
        Ok(data)
    }
}
fn studio_launch_config(
    db: &Db,
    s: &Session,
    h: &Host,
    a: &Value,
    root: &std::path::Path,
    editable: bool,
) -> Result<Value> {
    let broker_enabled = editable && h.controls;
    let engine_bin = broker_enabled
        .then(|| std::env::current_exe().ok())
        .flatten();
    Ok(json!({
        "root": root,
        "build": h.build,
        "instance": h.instance,
        "revision": h.revision,
        "controls": h.controls,
        "editable": editable,
        "brokerOps": if broker_enabled {
            json!(["revisionList", "revisionFeed", "revisionDiff", "revertRevision", "captureSnapshot", "patch", "bakePose", "undo", "redo"])
        } else {
            json!([])
        },
        "projectRoot": if broker_enabled { json!(db.root) } else { Value::Null },
        "session": if broker_enabled { json!(h.owner) } else { Value::Null },
        "actor": if broker_enabled { json!(s.actor) } else { Value::Null },
        "engineBin": engine_bin,
        "socket": h.socket,
        "token": h.channel,
        "width": a.int("width", 1280)?.clamp(320, 16384),
        "height": a.int("height", 720)?.clamp(240, 16384),
        "visible": a.flag("visible"),
        "profile": a.opt("profile"),
        "idleMs": a.int("idleMs", 1800000)?.clamp(60000, 86400000),
    }))
}

fn launch(db: &Db, s: &Session, h: &Host, a: &Value, mut command: Command) -> Result<Value> {
    let root = jobs::locate(db, &h.build)?;
    let dir = h.socket.parent().context("Missing local runtime folder")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(dir)?;
    }
    #[cfg(not(unix))]
    fs::create_dir(dir)?;
    let editable = a.flag("editable");
    let config = studio_launch_config(db, s, h, a, &root, editable)?;
    let log = project::local(&db.root, &format!(".engine/{}.log", h.instance))?;
    let mut child = command
        .arg(pack::root().join("tools/live/host.mjs"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(fs::File::create(&log)?)
        .spawn()?;
    serde_json::to_writer(child.stdin.take().context("local host input")?, &config)?;
    // The swaps of this game rely on every file of its first build. Reading them all takes a
    // second in a large game, so it happens while the browser starts.
    let files = thread::spawn(move || pack::verify_originals(&root));
    let start = Instant::now();
    loop {
        if let Some(exit) = child.try_wait()? {
            let msg = fs::read_to_string(&log)
                .unwrap_or_default()
                .replace(&h.channel, "[private]");
            bail!(
                "WebGPU host ended ({exit}) {}",
                msg.chars().take(1500).collect::<String>()
            )
        }
        if h.socket.exists()
            && let Ok(status) = h.request("status", &json!({}))
        {
            let whole = files.join().unwrap_or_else(|e| std::panic::resume_unwind(e));
            if let Err(e) = whole {
                let _ = h.request("close", &json!({}));
                let _ = child.kill();
                let _ = child.wait();
                return Err(e.context(format!("build {} is damaged on the drive", h.build)));
            }
            build::checked(db, &h.instance, &h.build)?;
            thread::spawn(move || {
                let _ = child.wait();
            });
            return Ok(status);
        }
        // The host gives up first, with a reason, after 150 seconds.
        if start.elapsed() > Duration::from_secs(165) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Development browser did not become ready within 165 seconds")
        }
        thread::sleep(Duration::from_millis(60));
    }
}
// Reserve first, then launch outside the write transaction. Replaying an open
// request can never replace a scene, even after a host fails or is closed.
fn open(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let build = a.text("build")?;
    if a.get("profile").is_some() {
        ensure!(
            matches!(
                a.text("profile")?,
                "auto" | "mobile" | "compact" | "standard" | "high" | "ultra"
            ),
            "expected auto, mobile, compact, standard, high or ultra profile"
        );
    }
    jobs::locate(db, build)?;
    // Resolve dependencies before reserving a durable launch request.
    let command = crate::browser::command()?;
    let mut created = false;
    let mut out = store::once(&db.sql, &s.actor, "runtime.open", a, |sql| {
        store::check_active(sql, s)?;
        let rev:String=sql.query_row("select revision from builds where id=? order by (revision=?) desc,created desc limit 1",params![build,s.head],|r|r.get(0))?;
        let name = store::token(sql, "game")?;
        let socket = crate::browser::ipc::directory(&store::token(sql, "live")?).join("game");
        let channel = store::token(sql, "local")?;
        sql.execute(
            "insert into development_games values(?,?,?,?,?,?,?,?,'starting',?)",
            params![
                name,
                s.actor,
                s.id,
                build,
                rev,
                socket.to_str(),
                channel,
                a.flag("controls"),
                store::now()
            ],
        )?;
        created = true;
        Ok(json!({"instance":name,"build":build,"revision":rev,"controls":a.flag("controls"),"editable":a.flag("editable")}))
    })?;
    let h = Host::get(db, s, out.text("instance")?)?;
    let status = if created {
        let res = launch(db, s, &h, a, command);
        let state = if res.is_ok() { "running" } else { "failed" };
        db.sql.execute(
            "update development_games set state=? where id=?",
            params![state, h.instance],
        )?;
        store::event(
            &db.sql,
            "runtime.open",
            &s.actor,
            &json!({"instance":h.instance,"state":state,"build":build,"controls":h.controls}),
        )?;
        if res.is_err()
            && let Some(dir) = h.socket.parent()
        {
            let _ = fs::remove_dir(dir);
        }
        res?
    } else if h.state == "running" {
        h.request("status", &json!({}))?
    } else {
        json!({"state":h.state})
    };
    out["status"] = status;
    Ok(out)
}
fn discover(db: &Db, s: &Session) -> Result<Value> {
    let mut query=db.sql.prepare("select id from development_games where actor=? and state in ('starting','running') order by created desc limit 64")?;
    let mut instances = vec![];
    for item in query.query_map([&s.actor], |r| r.get::<_, String>(0))? {
        let h = Host::get(db, s, &item?)?;
        let mut obj = h.info();
        obj["owner"] = json!(s.id == h.owner);
        match h.request("status", &json!({})) {
            Ok(status) => obj["status"] = status,
            Err(_) if h.state == "starting" => {}
            Err(_) => {
                obj["state"] = json!("unavailable");
            }
        }
        instances.push(obj)
    }
    Ok(json!({"instances":instances}))
}
fn associated(db: &Db, s: &Session, key: &str) -> Result<(Host, String)> {
    let v: Option<(String, String)> = db
        .sql
        .query_row(
            "select game,access from development_links where client=? and id=? and closed is null",
            params![s.id, id(key)?],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((instance, access)) = v else {
        return fault(
            "attachment_unknown",
            "Attach to a continuing game through runtime.attach",
            json!({}),
        );
    };
    Ok((Host::get(db, s, &instance)?, access))
}
struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct ClipArgs {
    frames: u32,
    fps: u32,
    audio: bool,
    buses: Vec<String>,
    format: &'static str,
}

fn clip_request(a: &Value) -> Result<Option<ClipArgs>> {
    let has_clip_arg = ["frames", "durationMs", "duration", "fps", "audio", "buses", "format"]
        .iter()
        .any(|k| a.get(*k).is_some());
    if !has_clip_arg {
        return Ok(None);
    }
    let fps = a.int("fps", 24)?;
    ensure!((1..=240).contains(&fps), "fps must be 1..240");
    let count_specs = ["frames", "durationMs", "duration"]
        .iter()
        .filter(|k| a.get(**k).is_some())
        .count();
    ensure!(
        count_specs <= 1,
        "choose at most one of frames, durationMs or duration"
    );
    let frames = if a.get("frames").is_some() {
        let n = a.int("frames", 1)?;
        ensure!((1..=18_000).contains(&n), "live clip frames must be 1..18000");
        n
    } else if a.get("durationMs").is_some() {
        let ms = a.int("durationMs", 0)?;
        ensure!(
            (100..=600_000).contains(&ms),
            "durationMs must be 100..600000"
        );
        ((f64::from(ms) * f64::from(fps) / 1000.0).round() as u32).clamp(2, 18_000)
    } else if let Some(dur) = a.get("duration") {
        let seconds = dur
            .as_f64()
            .filter(|v| v.is_finite() && *v >= 0.1 && *v <= 600.0)
            .context("duration must be 0.1..600.0 seconds")?;
        ((seconds * f64::from(fps)).round() as u32).clamp(2, 18_000)
    } else {
        1
    };
    let audio = match a.get("audio") {
        Some(v) => v.as_bool().context("audio must be a boolean")?,
        None => false,
    };
    let format = match a.get("format") {
        Some(v) => match v.as_str().context("format must be webm or mp4")? {
            "webm" => "webm",
            "mp4" => "mp4",
            _ => bail!("choose webm or mp4"),
        },
        None => "webm",
    };
    if frames == 1 && !audio && a.get("format").is_none() && a.get("buses").is_none() {
        return Ok(None);
    }
    ensure!(
        frames >= 2,
        "live clip capture requires frames >= 2, durationMs or duration"
    );
    ensure!(
        f64::from(frames) / f64::from(fps) <= 600.0 + 1e-6,
        "live clip duration cannot exceed 600 seconds"
    );
    if a.get("buses").is_some() {
        ensure!(audio, "buses requires audio: true");
    }
    let buses = if audio {
        audio::buses(a)?
    } else {
        vec!["master".into()]
    };
    Ok(Some(ClipArgs {
        frames,
        fps,
        audio,
        buses,
        format,
    }))
}

fn retain_preview_file(
    db: &Db,
    rev: &str,
    kind: &str,
    data: &[u8],
    meta: Value,
) -> Result<(Value, PathBuf)> {
    let item = evidence::retain(db, rev, kind, data, meta)?;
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
    project::atomic(&dest, data)?;
    Ok((item, dest))
}

fn make_thumbnail(db: &Db, rev: &str, png: &[u8], preview_of: &str) -> Result<Value> {
    let img = ::image::load_from_memory_with_format(png, ::image::ImageFormat::Png)?;
    let mut jpeg = Vec::new();
    for width in [768, 512, 320] {
        jpeg.clear();
        let small = img.thumbnail(width, 512).to_rgb8();
        JpegEncoder::new_with_quality(&mut jpeg, 81).encode_image(&small)?;
        if jpeg.len() <= 262144 {
            break;
        }
    }
    evidence::retain(
        db,
        rev,
        "image/jpeg",
        &jpeg,
        json!({"previewOf":preview_of}),
    )
}

fn capture_clip(db: &Db, h: &Host, a: &Value, clip: &ClipArgs) -> Result<Value> {
    let scratch = Scratch(project::local(
        &db.root,
        &format!(".engine/work/{}", store::token(&db.sql, "liveclip")?),
    )?);
    store::private_dir(&scratch.0)?;
    fs::create_dir(scratch.0.join("png"))?;
    let mut req = a.clone();
    req["frames"] = json!(clip.frames);
    req["fps"] = json!(clip.fps);
    req["audio"] = json!(clip.audio);
    req["buses"] = json!(clip.buses);
    req["work"] = json!(scratch.0);
    let mut result = h.request("captureClip", &req)?;
    let png_dir = scratch.0.join("png");
    let first_png = fs::read(png_dir.join("000000.png")).context("missing first live frame")?;
    ensure!(
        first_png.starts_with(b"\x89PNG\r\n\x1a\n") && first_png.len() >= 24,
        "host wrote an invalid live frame"
    );
    let dim = |buf: &[u8], i: usize| u32::from_be_bytes(buf[i..i + 4].try_into().unwrap());
    let (w, h_px) = (dim(&first_png, 16), dim(&first_png, 20));
    ensure!(
        (64..=16384).contains(&w) && (64..=16384).contains(&h_px),
        "unsupported live frame dimensions"
    );
    for i in 1..clip.frames {
        let path = png_dir.join(format!("{i:06}.png"));
        let mut head = [0u8; 24];
        fs::File::open(&path)
            .with_context(|| format!("missing live clip frame {i}"))?
            .read_exact(&mut head)?;
        ensure!(
            head.starts_with(b"\x89PNG\r\n\x1a\n") && dim(&head, 16) == w && dim(&head, 20) == h_px,
            "live frame {i} is invalid or changed dimensions during capture"
        );
    }
    let stamp = &result["stamp"];
    let input_build = stamp.opt("inputBuild").unwrap_or(&h.build);
    let input_revision = match stamp.opt("inputRevision") {
        Some(revision) => revision,
        None if input_build == h.build => &h.revision,
        None => bail!("capture from changed input lacks a revision"),
    };
    let base_meta = json!({
        "source": "WebGPU live output",
        "instance": h.instance,
        "build": h.build,
        "inputBuild": input_build,
        "inputRevision": input_revision,
        "tick": stamp["tick"],
        "lastTick": result["lastStamp"]["tick"],
        "frame": stamp["frame"],
        "width": w,
        "height": h_px,
        "frames": clip.frames,
        "fps": clip.fps
    });
    let (artifact, poster_path) =
        retain_preview_file(db, &h.revision, "image/png", &first_png, base_meta.clone())?;
    let thumb = make_thumbnail(db, &h.revision, &first_png, artifact.text("id")?)?;
    let audio_samples =
        (u64::from(clip.frames) * 48000 + u64::from(clip.fps) / 2) / u64::from(clip.fps);
    let mut has_audio = false;
    if clip.audio {
        if result["audioCapture"]["available"] == true {
            let rate = result["audioCapture"].int("sampleRate", 0)?;
            let captured = result["audioCapture"].int("frames", 0)?;
            ensure!(
                (8000..=192000).contains(&rate)
                    && captured >= 1
                    && u64::from(captured) <= u64::from(rate) * 610,
                "invalid live audio capture dimensions"
            );
            let raw = fs::read(scratch.0.join("audio.f32")).context("missing live audio samples")?;
            ensure!(raw.len() == captured as usize * 8, "incomplete live audio PCM");
            let (analysis, _, _) = audio::measure::analyze(&raw, rate)?;
            let mut floats = Vec::with_capacity(captured as usize * 2);
            for chunk in raw.chunks_exact(4) {
                floats.push(f32::from_le_bytes(chunk.try_into().unwrap()));
            }
            let wav_bytes = crate::clip::resample_stereo_wav(&floats, rate, audio_samples)?;
            crate::clip::validate_wav(&wav_bytes, audio_samples)?;
            fs::write(scratch.0.join("mix.wav"), &wav_bytes)?;
            let audio_meta = json!({
                "source": "live Web Audio game mix",
                "instance": h.instance,
                "build": h.build,
                "revision": h.revision,
                "rate": 48000,
                "sourceRate": rate,
                "capturedFrames": captured,
                "samples": audio_samples,
                "channels": 2,
                "buses": clip.buses,
                "tick": stamp["tick"],
                "lastTick": result["lastStamp"]["tick"]
            });
            let (audio_item, audio_path) =
                retain_preview_file(db, &h.revision, "audio/wav", &wav_bytes, audio_meta)?;
            result["audioArtifact"] = audio_item;
            result["audioPath"] = json!(audio_path);
            result["audioAnalysis"] = analysis;
            has_audio = true;
        } else {
            let reason = result["audioCapture"]
                .opt("unavailable")
                .unwrap_or("Live audio unavailable");
            result["audioUnavailable"] = json!(reason);
        }
    }
    let (enc_w, enc_h) = if clip.format == "mp4" {
        (w & !1, h_px & !1)
    } else {
        (w, h_px)
    };
    ensure!(enc_w >= 64 && enc_h >= 64, "live frame too small to encode");
    let clip_file = format!("delivery.{}", clip.format);
    let clip_dest = scratch.0.join(&clip_file);
    let mut encoding = crate::clip::encode_clip(
        db,
        &crate::clip::ClipSpec {
            input_dir: &scratch.0,
            format: clip.format,
            adapter: None,
            width: enc_w,
            height: enc_h,
            source_width: w,
            source_height: h_px,
            frames: clip.frames as usize,
            start: 0,
            fps: [clip.fps, 1],
            audio_samples: has_audio.then_some(audio_samples),
        },
        &clip_dest,
        &mut |_| Ok(()),
        || Ok(()),
    )?;
    encoding["codec"] = encoding["video"].clone();
    let video_bytes = fs::read(&clip_dest)?;
    let mime = if clip.format == "mp4" {
        "video/mp4"
    } else {
        "video/webm"
    };
    let mut video_meta = base_meta;
    video_meta["format"] = json!(clip.format);
    video_meta["hasAudio"] = json!(has_audio);
    video_meta["encoding"] = encoding.clone();
    let (video_item, video_path) =
        retain_preview_file(db, &h.revision, mime, &video_bytes, video_meta)?;
    result["artifact"] = artifact.clone();
    result["image"] = artifact;
    result["previews"] = json!([poster_path]);
    result["thumbnails"] = json!([thumb["id"]]);
    result["video"] = video_item;
    result["videoPath"] = json!(video_path);
    result["format"] = json!(clip.format);
    result["hasAudio"] = json!(has_audio);
    result["duration"] = json!(f64::from(clip.frames) / f64::from(clip.fps));
    result["encoding"] = encoding;
    Ok(result)
}

/// The game's picture size, made smaller in its own shape where a still may
/// not be that large.
fn still_size(width: Option<f64>, height: Option<f64>) -> [u64; 2] {
    let (w, h) = width.zip(height).filter(|&(w, h)| w >= 1. && h >= 1.).unwrap_or((1280., 720.));
    let scale = (3840. / w).min(2160. / h).min(1.);
    [w, h].map(|n| ((n * scale).round() as u64).max(64) & !1)
}

/// A long render would freeze the game, so another worker replays the game's
/// inputs to the frame's tick and traces the picture there.
fn path_traced(
    db: &Db,
    s: &Session,
    h: &Host,
    a: &Value,
    options: &crate::path_trace::Options,
) -> Result<Value> {
    for key in a.as_object().into_iter().flat_map(|o| o.keys()) {
        ensure!(
            matches!(key.as_str(), "session" | "requestKey" | "attachment" | "pathTrace"),
            "{key} does not combine with pathTrace"
        );
    }
    let mut seen = h.request("query", &json!({"parts":["camera"],"recording":true}))?;
    let stamp = seen["stamp"].take();
    let camera = &seen["camera"];
    ensure!(
        camera["eye"].is_array() && camera["projection"].is_null(),
        "pathTrace needs a scene with a perspective camera"
    );
    let recording: Value = serde_json::from_str(
        seen.opt("recording")
            .context("this development host is older than pathTrace. Open the game again")?,
    )?;
    let size = still_size(stamp["width"].as_f64(), stamp["height"].as_f64());
    // The game's own camera rows carry a clock in a fourth number.
    let place = |k: &str| camera[k].as_array().map(|v| &v[..v.len().min(3)]);
    let mut lens = json!({"eye":place("eye"),"target":place("target")});
    for key in ["fov", "roll"] {
        if camera[key].is_number() {
            lens[key] = camera[key].clone();
        }
    }
    let mut result = crate::preview::path_traced(
        db,
        s,
        &json!({
            "session":a["session"],"requestKey":a["requestKey"],
            "build":stamp.opt("inputBuild").unwrap_or(&h.build),
            "revision":stamp.opt("inputRevision").unwrap_or(&h.revision),
            "recording":recording,"tick":stamp["tick"],"camera":lens,
            "resolution":size,
            "pathTrace":options}),
    )?;
    result["artifact"] = result["image"].clone();
    result["instance"] = json!(h.instance);
    result["stamp"] = stamp;
    Ok(result)
}

fn validate_graphics_request(a: &Value) -> Result<(bool, serde_json::Map<String, Value>)> {
    let mut patch = serde_json::Map::new();
    let check_level = |name: &str, v: &Value| -> Result<Value> {
        let s = v
            .as_str()
            .with_context(|| format!("expected {name} to be auto, low, medium or high"))?;
        ensure!(
            matches!(s, "auto" | "low" | "medium" | "high"),
            "expected {name} to be auto, low, medium or high"
        );
        Ok(json!(s))
    };
    let check_toggle = |name: &str, v: &Value| -> Result<Value> {
        match v {
            Value::Bool(b) => Ok(json!(if *b { "on" } else { "off" })),
            Value::String(s) if matches!(s.as_str(), "auto" | "off" | "on") => Ok(json!(s)),
            _ => bail!("expected {name} to be auto, off or on"),
        }
    };
    if let Some(v) = a.get("quality") {
        let s = v.as_str().context("expected quality string")?;
        ensure!(
            matches!(s, "auto" | "mobile" | "compact" | "standard" | "high" | "ultra"),
            "expected quality auto, mobile, compact, standard, high or ultra"
        );
        patch.insert("quality".into(), json!(s));
    }
    if let Some(v) = a.get("outputResolution") {
        let s = v.as_str().context("expected outputResolution string")?;
        ensure!(
            matches!(
                s,
                "auto" | "540p" | "720p" | "900p" | "1080p" | "1440p" | "2160p" | "2880p" | "4320p" | "native"
            ),
            "expected outputResolution auto, 540p–4320p or native"
        );
        patch.insert("outputResolution".into(), json!(s));
    }
    if let Some(v) = a.get("resolution") {
        match v {
            Value::String(s) if s == "auto" => {
                patch.insert("resolution".into(), json!("auto"));
            }
            Value::Number(n) => {
                let scale = n.as_f64().context("invalid resolution scale")?;
                ensure!(
                    scale.is_finite() && (0.46..=2.0).contains(&scale),
                    "expected resolution \"auto\" or a scale between 0.46 and 2"
                );
                patch.insert("resolution".into(), json!(scale));
            }
            _ => bail!("expected resolution \"auto\" or a scale between 0.46 and 2"),
        }
    }
    if let Some(v) = a.get("antiAliasing") {
        let s = v.as_str().context("expected antiAliasing string")?;
        ensure!(matches!(s, "tsr" | "fxaa" | "off"), "expected antiAliasing tsr, fxaa or off");
        patch.insert("antiAliasing".into(), json!(s));
    }
    if let Some(v) = a.get("frameLimit") {
        match v {
            Value::String(s) if s == "auto" => {
                patch.insert("frameLimit".into(), json!("auto"));
            }
            Value::Number(n) => {
                let hz = n.as_u64().context("invalid frameLimit")?;
                ensure!(
                    matches!(hz, 30 | 40 | 60 | 90 | 120 | 144 | 165 | 240 | 360),
                    "expected frameLimit auto, 30, 40, 60, 90, 120, 144, 165, 240 or 360"
                );
                patch.insert("frameLimit".into(), json!(hz));
            }
            _ => bail!("expected frameLimit auto, 30, 40, 60, 90, 120, 144, 165, 240 or 360"),
        }
    }
    if let Some(v) = a.get("output") {
        let s = v.as_str().context("expected output string")?;
        ensure!(matches!(s, "auto" | "sdr" | "hdr"), "expected output auto, sdr or hdr");
        patch.insert("output".into(), json!(s));
    }
    if let Some(v) = a.get("shadowCacheMiB") {
        match v {
            Value::String(s) if s == "auto" => {
                patch.insert("shadowCacheMiB".into(), json!("auto"));
            }
            Value::Number(n) => {
                let mib = n
                    .as_u64()
                    .and_then(|x| u32::try_from(x).ok())
                    .context("expected shadowCacheMiB auto or a whole MiB value")?;
                patch.insert("shadowCacheMiB".into(), json!(mib));
            }
            _ => bail!("expected shadowCacheMiB auto or a whole MiB value"),
        }
    }
    if let Some(v) = a.get("vsync") {
        let s = v.as_str().context("expected vsync string")?;
        ensure!(matches!(s, "on" | "adaptive" | "off"), "expected vsync on, adaptive or off");
        patch.insert("vsync".into(), json!(s));
    }
    for key in ["shadows", "reflections", "geometry", "surfaceDetail", "postProcess"] {
        if let Some(v) = a.get(key) {
            patch.insert(key.into(), check_level(key, v)?);
        }
    }
    if let Some(v) = a.get("ambientOcclusion") {
        let s = v
            .as_str()
            .context("expected ambientOcclusion to be auto, off, low or high")?;
        ensure!(
            matches!(s, "auto" | "off" | "low" | "high"),
            "expected ambientOcclusion to be auto, off, low or high"
        );
        patch.insert("ambientOcclusion".into(), json!(s));
    }
    for key in ["bloom", "motionBlur", "depthOfField", "outerSunCascade", "distantCasterLod", "extendedLightGrid", "tsrSharpening"] {
        if let Some(v) = a.get(key) {
            patch.insert(key.into(), check_toggle(key, v)?);
        }
    }
    for key in ["keepOverrides", "reset", "resetAll"] {
        if let Some(v) = a.get(key) {
            let b = v.as_bool().with_context(|| format!("{key} must be a boolean"))?;
            if b || key == "keepOverrides" {
                patch.insert(key.into(), json!(b));
            }
        }
    }
    if let Some(v) = a.get("persist") {
        ensure!(v.is_boolean(), "persist must be a boolean");
    }
    let mutating = !patch.is_empty();
    Ok((mutating, patch))
}

fn inspect(db: &Db, s: &Session, h: &Host, op: &str, a: &Value) -> Result<Value> {
    if a.get("limit").is_some() {
        ensure!(
            (1..=2048).contains(&a.int("limit", 32)?),
            "limit must be 1..2048"
        )
    }
    if let Some(points) = a.get("hdrPoints") {
        let values=points.as_array().context("hdrPoints must contain [u,v] pairs")?;
        ensure!((1..=2048).contains(&values.len()) && values.iter().all(|v|
            v.as_array().is_some_and(|xy|xy.len()==2 && xy.iter().all(|n|
                n.as_f64().is_some_and(|p|(0.0..=1.0).contains(&p))))),
            "supply 1–2048 normalized [u,v] pairs");
    }
    if let Some(parts) = a["parts"].as_array() {
        for part in parts {
            ensure!(
                matches!(
                    part.as_str(),
                    Some(
                        "camera"
                            | "input"
                            | "gameplay"
                            | "renderer"
                            | "display"
                            | "lights"
                            | "shadows"
                            | "memory"
                            | "passes"
                            | "entities"
                            | "groups"
                            | "physics"
                            | "events"
                            | "ui"
                            | "audio"
                    )
                ),
                "unknown part {part}"
            )
        }
    }
    if op == "poll" {
        ensure!(
            matches!(
                a.opt("mode").unwrap_or("frames"),
                "frames" | "inputs" | "events"
            ),
            "unknown stream mode"
        );
        ensure!(
            (1..=10000).contains(&a.int("interval", 1)?) && a.int("timeoutMs", 0)? <= 10000,
            "interval must be 1..10000, timeoutMs 0..10000"
        );
        let watching: bool = db.sql.query_row(
            "select watching is not null from development_links where id=?",
            [a.text("attachment")?],
            |r| r.get(0),
        )?;
        ensure!(watching, "call runtime.subscribe before polling");
    }
    if op == "capture" && let Some(options) = crate::path_trace::Options::parse(a)? {
        return path_traced(db, s, h, a, &options);
    }
    if op == "capture"
        && let Some(clip) = clip_request(a)?
    {
        return capture_clip(db, h, a, &clip);
    }
    let mut result = h.request(op, a)?;
    if op == "trace" {
        let bytes=STANDARD.decode(result.text("gzip")?)?;
        ensure!(bytes.starts_with(&[0x1f,0x8b]),"missing trace header");
        result.as_object_mut().unwrap().remove("gzip");
        let meta=json!({"source":"Perfetto Chrome trace events","instance":h.instance,"build":h.build,
            "window":result["window"],"filename":"game.trace.json.gz","encoding":"gzip"});
        result["artifact"]=evidence::retain(db,&h.revision,"application/gzip",&bytes,meta)?;
    }
    if op == "capture" {
        let bytes = STANDARD.decode(result.text("png")?)?;
        ensure!(
            bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            "host returned an invalid capture"
        );
        result.as_object_mut().unwrap().remove("png");
        // Keep launch provenance and the edition of this particular presented frame.
        // A subsequent status query can already be observing a different input.
        let stamp = &result["stamp"];
        let input_build = stamp.opt("inputBuild").unwrap_or(&h.build);
        let input_revision = match stamp.opt("inputRevision") {
            Some(revision) => revision,
            None if input_build == h.build => &h.revision,
            None => bail!("capture from changed input lacks a revision"),
        };
        let meta = json!({"source":"WebGPU output","instance":h.instance,"build":h.build,
            "inputBuild":input_build,"inputRevision":input_revision,
            "tick":stamp["tick"],"frame":stamp["frame"],"width":result["width"],"height":result["height"],
            "alpha":stamp["alpha"],"gpuFrame":stamp["gpuFrame"]});
        let artifact=evidence::retain(db,&h.revision,"image/png",&bytes,meta)?;
        result["artifact"]=artifact;
    }
    Ok(result)
}
pub fn dispatch(db: &Db, s: &Session, name: &str, a: &Value) -> Result<Value> {
    db.sql.execute_batch(JOURNAL)?;
    let op = name.strip_prefix("runtime.").context("runtime command")?;
    match op {
        "open" => return open(db, s, a),
        "list" => return discover(db, s),
        "attach" => {
            if let Some(saved) = store::receipt(&db.sql, &s.actor, name, store::request(a)?, a)? {
                return Ok(saved);
            }
            let h = Host::get(db, s, a.text("instance")?)?;
            let access = a.opt("access").unwrap_or("read");
            ensure!(
                matches!(access, "read" | "control"),
                "access should be read or control"
            );
            if access == "control" {
                s.require("execute")?;
                if !h.controls {
                    return fault(
                        "runtime_read_only",
                        "The host owner did not enable control at launch",
                        json!({}),
                    );
                }
            }
            // Do not wait for the browser while holding the project's write
            // lock. Only a read-only status request may be retried here.
            let status = match h.request("status", &json!({})) {
                Err(e) if e.downcast_ref::<crate::error::Fault>()
                    .is_some_and(|f| f.0["code"] == "runtime_timeout") =>
                    h.request("status", &json!({}))?,
                result => result?,
            };
            return store::once(&db.sql, &s.actor, name, a, |sql| {
                store::check_active(sql, s)?;
                let current = Host::get(db, s, &h.instance)?;
                ensure!(current.state == "running", "Development game is no longer running");
                let key = store::token(sql, "watch")?;
                sql.execute(
                    "insert into development_links values(?,?,?,?,null,null)",
                    params![key, h.instance, s.id, access],
                )?;
                let mut v = h.info();
                v["access"] = json!(access);
                v["attachment"] = json!(key);
                v["status"] = status;
                store::event(
                    sql,
                    name,
                    &s.actor,
                    &json!({"session":s.id,"instance":h.instance,"attachment":key,"access":access}),
                )?;
                Ok(v)
            });
        }
        "close" => {
            return store::once(&db.sql, &s.actor, name, a, |sql| {
                let h = Host::get(db, s, a.text("instance")?)?;
                ensure!(
                    h.owner == s.id
                        || !db.sql.query_row(
                            "select closed is null from sessions where id=?",
                            [&h.owner],
                            |r| r.get::<_, bool>(0)
                        )?,
                    "only the owning session may close a game"
                );
                ensure!(h.state != "starting", "host is still starting");
                if h.socket.exists() {
                    h.request("close", &json!({}))?;
                }
                sql.execute(
                    "update development_links set closed=? where game=? and closed is null",
                    params![store::now(), h.instance],
                )?;
                sql.execute(
                    "update development_games set state='closed' where id=?",
                    [&h.instance],
                )?;
                sql.execute("delete from development_checks where game=?", [&h.instance])?;
                store::event(sql, name, &s.actor, &json!({"instance":h.instance}))?;
                Ok(json!({"instance":h.instance,"build":h.build,"closed":true}))
            });
        }
        "draft" => return draft::draft(db, s, a),
        "preflight" => return update::preflight(db, a),
        "apply" => return update::apply(db, s, a),
        _ => {}
    }
    if matches!(op, "subscribe" | "input" | "capture" | "trace" | "detach")
        && let Some(saved) = store::receipt(&db.sql, &s.actor, name, store::request(a)?, a)?
    {
        return Ok(saved);
    }
    let key = a.text("attachment")?;
    let (h, access) = associated(db, s, key)?;
    match op {
        "audio" | "audioCapture" | "audition" => audio::dispatch(db,s,&h,&access,name,op,a),
        "selection" => {
            let mut result = h.request("selection", a)?;
            if let Some(lb) = result.opt("liveBuild").map(str::to_owned) {
                result["build"] = json!(lb);
            }
            if let Some(lr) = result.opt("liveRevision").map(str::to_owned) {
                result["revision"] = json!(lr);
            }
            if let Ok(project) = store::read(&db.sql, &s.head)
                && let Some(rows) = result.get_mut("selection").and_then(Value::as_array_mut)
            {
                for row in rows {
                    if let Some(eid) = row.opt("entity").map(str::to_owned)
                        && let Some(ent) = project.by_id(&eid)
                    {
                        row["components"] = serde_json::to_value(&ent.components)?;
                    }
                }
            }
            result["headRevision"] = json!(s.head);
            if a.flag("capture")
                && let Some(b64) = result.as_object_mut().and_then(|o| o.remove("png"))
                && let Some(text) = b64.as_str()
            {
                let bytes = STANDARD.decode(text)?;
                ensure!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"), "invalid selection capture");
                let meta = json!({
                    "source": "WebGPU live selection",
                    "instance": h.instance,
                    "build": h.build,
                    "revision": s.head,
                    "tick": result["tick"],
                    "frame": result["frame"],
                    "viewMode": result["viewMode"],
                    "overlays": result["overlays"],
                    "annotated": result["annotated"],
                    "width": result["width"],
                    "height": result["height"],
                });
                let (artifact, path) = retain_preview_file(db, &h.revision, "image/png", &bytes, meta)?;
                let thumb = make_thumbnail(db, &h.revision, &bytes, artifact.text("id")?)?;
                result["artifact"] = artifact;
                result["previews"] = json!([path]);
                result["thumbnails"] = json!([thumb["id"]]);
            }
            Ok(result)
        }
        "edit" => {
            if access != "control" || !h.controls {
                return fault(
                    "runtime_read_only",
                    "Live editing requires an opted-in control attachment",
                    json!({}),
                );
            }
            if let Some(v) = a.get("historyOpen") {
                ensure!(v.is_boolean(), "historyOpen must be a boolean");
            }
            if let Some(v) = a.get("freezeShadows") {
                ensure!(v.is_boolean(), "freezeShadows must be a boolean");
            }
            if let Some(v) = a.get("resampleShadows") {
                ensure!(v.is_boolean(), "resampleShadows must be a boolean");
            }
            if let Some(hl) = a.get("shadowHighlight")
                && !hl.is_null()
            {
                let obj = hl
                    .as_object()
                    .context("shadowHighlight must be an object or null")?;
                for (k, v) in obj {
                    let text = v
                        .as_str()
                        .with_context(|| format!("shadowHighlight.{k} must be a string"))?;
                    ensure!(!text.is_empty() && text.len() <= 256, "shadowHighlight.{k} must be 1–256 bytes");
                    match k.as_str() {
                        "rowId" | "asset" => {}
                        "cascade" => ensure!(
                            matches!(text, "near" | "far" | "distant0" | "distant1" | "detail"),
                            "invalid shadowHighlight.cascade"
                        ),
                        "lod" => ensure!(
                            matches!(text, "fine" | "coarse" | "foundation" | "static"),
                            "invalid shadowHighlight.lod"
                        ),
                        "bucket" => ensure!(
                            matches!(text, "static" | "dynamic"),
                            "invalid shadowHighlight.bucket"
                        ),
                        _ => bail!("unknown shadowHighlight field {k}"),
                    }
                }
            }
            if let Some(sel) = a.get("select") {
                let ids = sel.as_array().context("select must be an array of entity IDs")?;
                ensure!(ids.len() <= 256, "select up to 256 entities");
                for item in ids {
                    let text = item.as_str().context("select entries must be entity ID strings")?;
                    ensure!(!text.is_empty() && text.len() <= 128, "invalid entity ID in select");
                }
            }
            let mut result = h.request("edit", a)?;
            if let Some(lb) = result.opt("liveBuild").map(str::to_owned) {
                result["build"] = json!(lb);
            }
            if let Some(lr) = result.opt("liveRevision").map(str::to_owned) {
                result["revision"] = json!(lr);
            }
            Ok(result)
        }
        "graphics" => {
            let (mutating, patch) = validate_graphics_request(a)?;
            if !mutating {
                let mut result = h.request("graphics", &json!({}))?;
                result["instance"] = json!(h.instance);
                result["build"] = result
                    .opt("build")
                    .map(|b| json!(b))
                    .unwrap_or_else(|| json!(h.build));
                return Ok(result);
            }
            s.require("execute")?;
            if access != "control" || !h.controls {
                return fault(
                    "runtime_read_only",
                    "Changing live graphics settings requires an opted-in control attachment",
                    json!({}),
                );
            }
            if let Some(req_key) = a.opt("requestKey")
                && let Some(saved) = store::receipt(&db.sql, &s.actor, name, req_key, a)?
            {
                return Ok(saved);
            }
            let persist = a.flag("persist");
            let audit = json!({
                "instance": h.instance,
                "build": h.build,
                "attachment": key,
                "session": s.id,
                "patch": patch,
                "persist": persist,
                "source": "development graphics"
            });
            let start = store::event(&db.sql, "runtime.graphics.request", &s.actor, &audit)?;
            let mut result = match h.request("graphics", &json!({"patch": patch, "persist": persist})) {
                Ok(res) => res,
                Err(err) => {
                    store::event(
                        &db.sql,
                        "runtime.graphics.failed",
                        &s.actor,
                        &json!({"request": start, "reason": err.to_string()}),
                    )?;
                    return Err(err);
                }
            };
            result["instance"] = json!(h.instance);
            result["build"] = result
                .opt("build")
                .map(|b| json!(b))
                .unwrap_or_else(|| json!(h.build));
            if a.opt("requestKey").is_some() {
                store::once(&db.sql, &s.actor, name, a, |sql| {
                    let seq = store::event(
                        sql,
                        name,
                        &s.actor,
                        &json!({"request": start, "applied": result["applied"]}),
                    )?;
                    let mut out = result.clone();
                    out["audit"] = json!(seq);
                    Ok(out)
                })
            } else {
                let seq = store::event(
                    &db.sql,
                    name,
                    &s.actor,
                    &json!({"request": start, "applied": result["applied"]}),
                )?;
                result["audit"] = json!(seq);
                Ok(result)
            }
        }
        "query" | "ui" | "poll" | "feel" | "window" => inspect(db, s, &h, op, a),
        "capture" | "trace" => {
            let result = inspect(db, s, &h, op, a)?;
            store::once(&db.sql, &s.actor, name, a, |_| Ok(result))
        }
        "subscribe" => store::once(&db.sql, &s.actor, name, a, |sql| {
            let ids: Vec<String> =
                serde_json::from_value(a.get("entities").cloned().unwrap_or(json!([])))?;
            ensure!(ids.len() <= 256, "watch up to 256 entities");
            for name in &ids {
                id(name)?;
            }
            let res = h.request(op, a)?;
            sql.execute(
                "update development_links set watching=? where id=? and closed is null",
                params![serde_json::to_string(&ids)?, key],
            )?;
            Ok(res)
        }),
        "detach" => store::once(&db.sql, &s.actor, name, a, |sql| {
            let res = if h.socket.exists() {
                h.request(op, a)?
            } else {
                json!({"instance":h.instance,"build":h.build,"detached":true})
            };
            sql.execute(
                "update development_links set closed=? where id=?",
                params![store::now(), key],
            )?;
            store::event(
                sql,
                name,
                &s.actor,
                &json!({"instance":h.instance,"session":s.id,"attachment":key}),
            )?;
            Ok(res)
        }),
        "input" => {
            if access != "control" || !h.controls {
                return fault(
                    "runtime_read_only",
                    "This attachment is read-only. Control requires an opted-in host, execute and an explicit control attachment",
                    json!({}),
                );
            }
            let actions = a["actions"].as_array().context("expected actions")?;
            ensure!((1..=512).contains(&actions.len()), "use 1..512 actions");
            let mut wait = 0;
            for action in actions {
                match action.text("type")? {
                    "down" | "up" | "press" => {
                        ensure!(action.text("key")?.len() <= 50, "invalid input key")
                    }
                    "wait" => {
                        wait += action.int("ms", 50)?.min(60_000);
                        ensure!(wait <= 300_000, "wait limit is 300000 ms per batch")
                    }
                    "reveal" => {
                        action.text("node")?;
                        ensure!(action["key"].is_string()||action["key"].is_i64(),"reveal requires a virtual item key")
                    }
                    "gamepad" => ensure!(matches!(action.text("key")?,"DPadUp"|"DPadDown"|"DPadLeft"|"DPadRight"|"Accept"|"Back"|"Previous"|"Next"),"invalid UI controller key"),
                    "activate" | "focus" => {
                        action.text("node")?;
                    }
                    "click" | "pointer" | "pointerdown" | "pointerup" | "wheel" | "text" | "tab" | "viewport" | "preview" | "push" | "pop" => {}
                    _ => bail!("unsupported input action"),
                }
            }
            ensure!(
                serde_json::to_vec(a)?.len() <= 4 * 1024 * 1024,
                "input batch exceeds 4 MiB"
            );
            let audit = json!({"instance":h.instance,"build":h.build,"attachment":key,
                "session":s.id,"actions":actions,"key":store::request(a)?,"source":"development intervention"});
            let start = store::event(&db.sql, "runtime.input.request", &s.actor, &audit)?;
            let mut data = a.clone();
            data["requestKey"] = json!(store::request_hash(a));
            let result = match h.request(op, &data) {
                Ok(res) => res,
                Err(err) => {
                    store::event(
                        &db.sql,
                        "runtime.input.failed",
                        &s.actor,
                        &json!({"request":start,"reason":err.to_string()}),
                    )?;
                    return Err(err);
                }
            };
            store::once(&db.sql, &s.actor, name, a, |sql| {
                let seq = store::event(
                    sql,
                    name,
                    &s.actor,
                    &json!({"request":start,"observed":result}),
                )?;
                let mut result = result;
                result["audit"] = json!(seq);
                Ok(result)
            })
        }
        _ => bail!("unknown runtime operation"),
    }
}
/// Privileged development-only updates share one authorization and audit
/// boundary. Payloads are constructed from validated project data by Rust.
pub fn intervene(
    db: &Db,
    s: &Session,
    op: &str,
    a: &Value,
    payload: &Value,
) -> Result<Value> {
    ensure!(
        matches!(
            op,
            "modelSwap" | "sceneSwap" | "materialSwap" | "programSwap" | "uiSwap" | "pluginSwap" | "paramSwap" | "gpuSwap" | "resourceSwap" | "environmentSwap"
        ),
        "unsupported runtime replacement"
    );
    s.require("execute")?;
    let name = format!("runtime.{op}");
    let key = store::request(a)?;
    if let Some(result) = store::receipt(&db.sql, &s.actor, &name, key, a)? {
        return Ok(result);
    }
    let attachment = a.text("attachment")?;
    let (h, access) = associated(db, s, attachment)?;
    if access != "control" || !h.controls {
        return fault(
            "runtime_read_only",
            "Updating a running development game requires an opted-in control attachment",
            json!({}),
        );
    }
    let detail = json!({"session":s.id,"instance":h.instance,"build":h.build,"operation":op,"attachment":attachment,
        "key":key,"digest":store::request_hash(payload)});
    let event = store::event(&db.sql, "runtime.intervention.request", &s.actor, &detail)?;
    let mut data = payload.clone();
    data["requestKey"] = json!(store::request_hash(a));
    let mut result = match h.request(op, &data) {
        Ok(value) => value,
        Err(err) => {
            store::event(
                &db.sql,
                "runtime.intervention.failed",
                &s.actor,
                &json!({"request":event,"reason":err.to_string()}),
            )?;
            return Err(err);
        }
    };
    normalize_intervention(op, &mut result);
    store::once(&db.sql, &s.actor, &name, a, |sql| {
        result["audit"] = json!(store::event(
            sql,
            &name,
            &s.actor,
            &json!({"request":event,"observation":crate::error::small(&result)})
        )?);
        Ok(result)
    })
}
// A game launched by an earlier development worker can keep running across
// a host upgrade. Preserve its migration report before store::once adds the
// public retry receipt. New workers already call this field epoch.
fn normalize_intervention(op: &str, result: &mut Value) {
    if op == "pluginSwap"
        && let Some(row) = result.as_object_mut()
        && let Some(epoch) = row.remove("receipt")
    {
        row.entry("epoch").or_insert(epoch);
    }
}

#[test]
fn plugin_change_survives_old_and_new_worker_envelopes() {
    let change = json!({"from":"first","to":"second","tick":87,"input":{"result":{"kept":4}}});
    for field in ["receipt", "epoch"] {
        let mut result = json!({"instance":"running","tick":87,field:change});
        normalize_intervention("pluginSwap", &mut result);
        assert!(result.get("receipt").is_none());
        result["receipt"] = json!({"id":"stored","key":"k"});
        assert_eq!(result["epoch"], change);
        assert_eq!(result["receipt"]["key"], "k");
    }
}

#[test]
fn live_clip_request_validates_modes_and_budgets() {
    assert!(clip_request(&json!({"attachment":"watch_1"})).unwrap().is_none());
    assert!(clip_request(&json!({"frames":1})).unwrap().is_none());
    let by_frames = clip_request(&json!({"frames":24,"fps":12,"audio":true,"format":"mp4"}))
        .unwrap()
        .unwrap();
    assert_eq!(by_frames.frames, 24);
    assert_eq!(by_frames.fps, 12);
    assert!(by_frames.audio);
    assert_eq!(by_frames.format, "mp4");
    let by_ms = clip_request(&json!({"durationMs":1500,"fps":20})).unwrap().unwrap();
    assert_eq!(by_ms.frames, 30);
    let by_sec = clip_request(&json!({"duration":2.0,"fps":24})).unwrap().unwrap();
    assert_eq!(by_sec.frames, 48);
    assert!(clip_request(&json!({"frames":20,"durationMs":1000})).is_err());
    assert!(clip_request(&json!({"audio":true})).is_err());
    assert!(clip_request(&json!({"format":"mp4"})).is_err());
    assert!(clip_request(&json!({"frames":10,"buses":["music"]})).is_err());
    assert!(clip_request(&json!({"frames":300,"fps":10})).is_ok()); // 30s within 600s limit
    assert!(clip_request(&json!({"frames":6010,"fps":10})).is_err()); // 601s > 600s limit
    assert!(clip_request(&json!({"frames":18_001,"fps":60})).is_err()); // > 18000 frames
}

#[test]
fn studio_launch_config_gates_broker_ops_on_editable_and_controls() {
    let dir_path = std::env::temp_dir().join(format!(
        "pe-studio-cfg-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir_path).unwrap();
    let _guard = Scratch(dir_path.clone());
    let proj = dir_path.join("demo");
    let svc = crate::service::Service {
        actor: "local".into(),
        allowed: crate::service::GRANTS.iter().map(|s| s.to_string()).collect(),
        scope: None,
        submitted_namespace: None,
        state: dir_path.join("state"),
    };
    svc.call(
        "project.create",
        json!({"path": proj, "template": "blank", "requestKey": "k-c"}),
    )
    .unwrap();
    let opened = svc
        .call(
            "session.open",
            json!({"project": proj, "branch": "main", "requestKey": "k-s"}),
        )
        .unwrap();
    let (db, s) = svc.connect(opened["session"].as_str().unwrap()).unwrap();
    let host_ctrl = Host {
        instance: "game_1".into(),
        owner: s.id.clone(),
        build: "b_1".into(),
        revision: s.head.clone(),
        socket: dir_path.join("sock"),
        channel: "tok".into(),
        controls: true,
        state: "running".into(),
    };
    let cfg_on = studio_launch_config(&db, &s, &host_ctrl, &json!({}), &dir_path, true).unwrap();
    let ops: Vec<&str> = cfg_on["brokerOps"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(ops.contains(&"revisionList"));
    assert!(ops.contains(&"revisionDiff"));
    assert!(ops.contains(&"revertRevision"));
    assert!(ops.contains(&"captureSnapshot"));
    assert_eq!(cfg_on["session"], json!(s.id));
    assert!(cfg_on["projectRoot"].is_string());

    // Read-only (controls: false) or non-editable hosts must not receive broker credentials/ops.
    let cfg_no_edit = studio_launch_config(&db, &s, &host_ctrl, &json!({}), &dir_path, false).unwrap();
    assert_eq!(cfg_no_edit["brokerOps"], json!([]));
    assert!(cfg_no_edit["session"].is_null());

    let host_ro = Host { controls: false, ..host_ctrl };
    let cfg_ro = studio_launch_config(&db, &s, &host_ro, &json!({}), &dir_path, true).unwrap();
    assert_eq!(cfg_ro["brokerOps"], json!([]));
    assert!(cfg_ro["session"].is_null());
}

#[cfg(test)]
#[test]
fn a_traced_still_keeps_the_shape_of_the_window() {
    let size = |w: f64, h: f64| still_size(Some(w), Some(h));
    assert_eq!(size(1280., 720.), [1280, 720]);
    assert_eq!(size(2560., 1440.), [2560, 1440]);
    assert_eq!(size(5120., 2880.), [3840, 2160]);
    assert_eq!(size(1200., 2600.), [996, 2160]);
    assert_eq!(size(1279., 721.), [1278, 720]);
    assert_eq!(still_size(None, Some(720.)), [1280, 720]);
}

#[cfg(test)]
#[test]
fn runtime_graphics_validation_checks_all_knobs_and_read_vs_write() {
    let (mutating, patch) = validate_graphics_request(&json!({"attachment": "watch_1"})).unwrap();
    assert!(!mutating && patch.is_empty());

    let (mutating, patch) = validate_graphics_request(&json!({
        "attachment": "watch_1",
        "quality": "high",
        "outputResolution": "1080p",
        "resolution": 0.75,
        "antiAliasing": "fxaa",
        "frameLimit": 60,
        "output": "hdr",
        "shadowCacheMiB": 16,
        "shadows": "low",
        "ambientOcclusion": "off",
        "reflections": "medium",
        "geometry": "low",
        "surfaceDetail": "medium",
        "postProcess": "low",
        "bloom": true,
        "motionBlur": "off",
        "depthOfField": false,
        "tsrSharpening": "on",
        "reset": true,
        "persist": false
    }))
    .unwrap();
    assert!(mutating);
    assert_eq!(patch["quality"], "high");
    assert_eq!(patch["bloom"], "on");
    assert_eq!(patch["depthOfField"], "off");
    assert_eq!(patch["shadows"], "low");
    assert!(patch.get("persist").is_none());

    for bad in [
        json!({"quality": "extreme"}),
        json!({"outputResolution": "999p"}),
        json!({"resolution": 0.1}),
        json!({"antiAliasing": "msaa"}),
        json!({"frameLimit": 77}),
        json!({"output": "rec2020"}),
        json!({"shadowCacheMiB": -1}),
        json!({"vsync": "triple"}),
        json!({"shadows": "off"}),
        json!({"ambientOcclusion": "medium"}),
        json!({"bloom": "maybe"}),
        json!({"reset": "yes"}),
    ] {
        assert!(validate_graphics_request(&bad).is_err(), "expected failure for {bad}");
    }
}
