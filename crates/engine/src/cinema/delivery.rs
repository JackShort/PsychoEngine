//! Optional adapters, separate from image production. No arbitrary command,
//! shell fragment, flags, paths or scene data enter from a script.
use super::*;
#[path = "audio_match.rs"]
mod audio_match;
use std::{
    io::Write,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn invoke(
    mut command: Command,
    settings: Option<&Value>,
    work: &Path,
    label: &str,
) -> Result<String> {
    let report = work.join("adapter.log");
    let errors = work.join("adapter.err");
    let mut child = command
        .current_dir(work)
        .stdout(fs::File::create(&report)?)
        .stderr(fs::File::create(&errors)?)
        .stdin(if settings.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .spawn()
        .with_context(|| {
            format!("optional {label} adapter unavailable. Master files are intact")
        })?;
    if let Some(v) = settings {
        child
            .stdin
            .take()
            .context("encoder stdin unavailable")?
            .write_all(&serde_json::to_vec(v)?)?;
    }
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            let text = fs::read_to_string(&report)?;
            if !status.success() {
                let details = fs::read_to_string(&errors).unwrap_or_default();
                bail!(
                    "{label} failed. Masters are intact. {}",
                    format!("{text} {details}")
                        .chars()
                        .take(3000)
                        .collect::<String>()
                )
            }
            return Ok(text);
        }
        if start.elapsed() > Duration::from_secs(7200) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("{label} timed out. Masters are intact")
        }
        thread::sleep(Duration::from_millis(20));
    }
}
fn external(
    dir: &Path,
    work: &Path,
    fmt: &str,
    plan: &Plan,
    [width, height]: [u32; 2],
) -> Result<Value> {
    let s = &plan.settings;
    let [p, q] = plan.sequence.fps;
    let ffmpeg = std::env::var_os("ENGINE_FFMPEG").unwrap_or_else(|| "ffmpeg".into());
    let ffprobe = std::env::var_os("ENGINE_FFPROBE").unwrap_or_else(|| "ffprobe".into());
    let mut preflight = Command::new(&ffprobe);
    preflight.arg("-version");
    invoke(preflight, None, work, "ffprobe")?;
    let mut capabilities = Command::new(&ffmpeg);
    capabilities.args(["-hide_banner", "-encoders"]);
    let codecs = invoke(capabilities, None, work, "ffmpeg")?;
    let (video, audio) = if fmt == "mp4" {
        ("libx264", "aac")
    } else {
        ("libvpx-vp9", "libopus")
    };
    ensure!(
        codecs.contains(video) && (!s.has("wav") || codecs.contains(audio)),
        "ffmpeg build lacks {video} or {audio}. Master files are intact"
    );
    let mut cmd = Command::new(&ffmpeg);
    cmd.args([
        "-nostdin",
        "-hide_banner",
        "-v",
        "error",
        "-n",
        "-framerate",
        &format!("{p}/{q}"),
        "-start_number",
        &s.range[0].to_string(),
        "-i",
    ])
    .arg(dir.join("png/%06d.png"));
    if s.has("wav") {
        cmd.arg("-i")
            .arg(dir.join("mix.wav"))
            .args(["-c:a", audio, "-ar", "48000", "-b:a", "192k"]);
    }
    cmd.args([
        "-frames:v",
        &s.frames.len().to_string(),
        "-c:v",
        video,
        "-pix_fmt",
        "yuv420p",
        "-vf",
        &format!("scale={width}:{height}:flags=lanczos:out_color_matrix=bt709:out_range=tv"),
        "-color_primaries",
        "bt709",
        "-colorspace",
        "bt709",
        "-color_trc",
        "iec61966-2-1",
        "-color_range",
        "tv",
    ]);
    if fmt == "mp4" {
        cmd.args(["-crf", "16", "-preset", "medium", "-movflags", "+faststart"]);
    } else {
        cmd.args(["-crf", "19", "-b:v", "0", "-row-mt", "1"]);
    }
    let name = format!("delivery.{fmt}");
    cmd.arg(&name);
    invoke(cmd, None, work, "ffmpeg")?;
    let mut probe = Command::new(ffprobe);
    probe.args(["-v","error","-count_frames","-show_entries",
        "stream=width,height,codec_name,codec_type,nb_read_frames,channels,sample_rate,duration:format=duration","-of","json",&name]);
    let report: Value = serde_json::from_str(&invoke(probe, None, work, "ffprobe")?)?;
    let streams = report["streams"].as_array().context("no encoded streams")?;
    let stream = streams
        .iter()
        .find(|v| v["codec_type"] == "video")
        .context("video missing")?;
    let decoded = stream.text("nb_read_frames")?.parse::<usize>()?;
    let seconds = report["format"].text("duration")?.parse::<f64>()?;
    ensure!(
        decoded == s.frames.len() && stream["width"] == width && stream["height"] == height,
        "bad decoded frame count or extent"
    );
    let mut samples = None;
    if s.has("wav") {
        let sound = streams
            .iter()
            .find(|v| v["codec_type"] == "audio")
            .context("audio missing")?;
        ensure!(
            sound["sample_rate"] == "48000" && sound["channels"] == 2,
            "bad audio layout"
        );
        // Decode actual delivered audio. A stream duration cannot reveal
        // clipped packets or missing delay compensation.
        let mut decode = Command::new(ffmpeg);
        decode.args([
            "-nostdin",
            "-hide_banner",
            "-v",
            "error",
            "-n",
            "-i",
            &name,
            "-map",
            "0:a:0",
            "-vn",
            "-acodec",
            "pcm_s16le",
            "-ar",
            "48000",
            "-ac",
            "2",
            "-f",
            "s16le",
            "decoded.raw",
        ]);
        invoke(decode, None, work, "ffmpeg audio decoder")?;
        samples = Some(fs::metadata(work.join("decoded.raw"))?.len() / 4);
    }
    Ok(
        json!({"format":fmt,"adapter":"ffmpeg","decoded":decoded,"video":video,"audio":s.has("wav").then_some(audio),
        "width":stream["width"],"height":stream["height"],"sampleRate":samples.map(|_|48000),"channels":samples.map(|_|2),
        "delayCompensation":samples.map(|_|"FFmpeg demux and PCM decode"),
        "seconds":seconds,"samples":samples,"colors":"BT.709 primaries, sRGB transfer, limited YUV","probe":report}),
    )
}
pub(super) fn encode(db: &Db, id: &str, plan: &Plan, a: &Value) -> Result<Value> {
    encode_checked(db, id, plan, a, || Ok(()))
}
pub(super) fn encode_checked(
    db: &Db,
    id: &str,
    plan: &Plan,
    a: &Value,
    active: impl FnOnce() -> Result<()>,
) -> Result<Value> {
    let s = &plan.settings;
    let fmt = a.text("format")?;
    ensure!(
        a.get("width").is_some() == a.get("height").is_some(),
        "set both width and height for a smaller viewing copy"
    );
    let width = a.int("width", s.width)?;
    let height = a.int("height", s.height)?;
    ensure!(
        width % 2 == 0
            && height % 2 == 0
            && (64..=s.width).contains(&width)
            && (64..=s.height).contains(&height),
        "use even movie dimensions of at least 64 without upscaling"
    );
    ensure!(
        width * s.height == height * s.width,
        "preserve the original aspect ratio for movie delivery"
    );
    let reduced = width != s.width;
    ensure!(matches!(fmt, "webm" | "mp4"), "choose webm or mp4");
    ensure!(
        s.has("png") && s.frames.len() == (s.range[1] - s.range[0]) as usize,
        "encode a complete, contiguous PNG sequence. Selected review images remain available"
    );
    let default = if fmt == "webm" {
        "webcodecs"
    } else if cfg!(target_os = "macos") && std::env::var_os("ENGINE_FFMPEG").is_none() {
        "avfoundation"
    } else {
        "ffmpeg"
    };
    let adapter = a.opt("adapter").unwrap_or(default);
    let dir = plan::folder(db, id)?;
    let work = Scratch(project::local(
        &db.root,
        &format!(".engine/work/{}", store::token(&db.sql, "encode")?),
    )?);
    store::private_dir(&work.0)?;
    let [p, q] = plan.sequence.fps;
    let frame_seconds = q as f64 / p as f64;
    let duration = s.frames.len() as f64 * frame_seconds;
    let samples = plan.sequence.sample(s.range[1]) - plan.sequence.sample(s.range[0]);
    let settings = json!({"frames":s.frames.len(),"start":s.range[0],"width":width,"height":height,"sourceWidth":s.width,"sourceHeight":s.height,"fps":[p,q],
        "audio":s.has("wav"),"samples":if s.has("wav"){samples}else{0}});
    let mut report = match adapter {
        "webcodecs" => {
            ensure!(fmt == "webm", "the WebCodecs adapter supports WebM");
            let mut cmd = crate::browser::command()?;
            cmd.arg(pack::root().canonicalize()?.join("tests/cinema-encode.mjs"))
                .arg(&dir)
                .arg(&work.0);
            let value: Value =
                serde_json::from_str(&invoke(cmd, Some(&settings), &work.0, "WebCodecs")?)?;
            ensure!(value["ok"] == true, "delivery decoder rejected video");
            value
        }
        #[cfg(target_os = "macos")]
        "avfoundation" => {
            ensure!(fmt == "mp4", "the AVFoundation adapter supports MP4");
            let script = work.0.join("delivery.swift");
            fs::write(&script, include_bytes!("mp4.swift"))?;
            let mut cmd = Command::new("/usr/bin/swift");
            cmd.args([
                "-swift-version",
                "5",
                "-suppress-warnings",
                "-module-cache-path",
            ])
            .arg(work.0.join("modules"))
            .arg(&script)
            .arg(dir.join("png"));
            if s.has("wav") {
                cmd.arg(dir.join("mix.wav"));
            }
            let value: Value =
                serde_json::from_str(&invoke(cmd, Some(&settings), &work.0, "AVFoundation")?)?;
            ensure!(value["ok"] == true, "AVFoundation rejected video");
            value
        }
        "ffmpeg" => external(&dir, &work.0, fmt, plan, [width, height])?,
        _ => bail!(
            "unsupported encoder. Choose webcodecs, avfoundation on macOS or ffmpeg. Masters are intact"
        ),
    };
    ensure!(
        report["decoded"] == s.frames.len()
            && report["width"] == width
            && report["height"] == height,
        "delivery decoder rejected frame count or extent"
    );
    if s.has("wav") {
        ensure!(
            report["sampleRate"] == 48000 && report["channels"] == 2,
            "delivery decoder rejected audio layout"
        );
        ensure!(
            report["samples"]
                .as_u64()
                .is_some_and(|n| n.abs_diff(samples) <= (48000. * frame_seconds).ceil() as u64),
            "decoded audio drift exceeds one video frame"
        );
        let decoded = report["samples"]
            .as_u64()
            .context("missing delivery sample count")?;
        report["waveform"] = audio_match::compare(
            &dir.join("mix.wav"),
            &work.0.join("decoded.raw"),
            samples,
            decoded,
            (48000. * frame_seconds).ceil() as u32,
        )?;
    }
    ensure!(
        report["seconds"]
            .as_f64()
            .is_some_and(|t| (t - duration).abs() <= frame_seconds),
        "encoded duration mismatch"
    );
    let name = format!("delivery.{fmt}");
    let src = project::local(&work.0, &name)?;
    ensure!(
        src.is_file() && src.metadata()?.len() > 0,
        "missing delivery output"
    );
    let name = if reduced {
        format!("delivery-{width}x{height}.{fmt}")
    } else {
        name
    };
    let dest = project::local(&dir, &name)?;
    active()?;
    fs::rename(src, dest)?;
    report["sourceSize"] = json!([s.width, s.height]);
    report["downsampled"] = json!(reduced);
    report["plan"] = json!(id);
    report["build"] = json!(plan.build);
    report["path"] = json!(format!("{}/{name}", plan::root(id)));
    report["media"] = records::audit_file(&dir, &name)?;
    report["fps"] = json!(plan.sequence.fps);
    report["verified"] = json!(true);
    records::json_file(&dir, &format!("{name}.json"), &report)?;
    Ok(report)
}
