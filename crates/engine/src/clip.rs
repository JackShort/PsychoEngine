//! Shared video-clip and 48 kHz stereo PCM WAV encoding/validation utilities.
//!
//! Used by `engine::preview`, `engine::live`, and the compiled `pe-cinema` plugin.
use crate::{
    error::Args,
    pack, project,
    store::{self, Db},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[path = "clip/audio_match.rs"]
mod audio_match;

pub fn wav(pcm: &[[f32; 2]]) -> Result<Vec<u8>> {
    let len = u32::try_from(pcm.len() * 4)?;
    let mut bytes = Vec::with_capacity(44 + len as usize);
    bytes.extend(b"RIFF");
    bytes.extend((len + 36).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(2u16.to_le_bytes());
    bytes.extend(48000u32.to_le_bytes());
    bytes.extend(192000u32.to_le_bytes());
    bytes.extend(4u16.to_le_bytes());
    bytes.extend(16u16.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend(len.to_le_bytes());
    for v in pcm.iter().flatten() {
        let n = (*v * 32768.).round().clamp(-32768., 32767.) as i16;
        bytes.extend(n.to_le_bytes());
    }
    Ok(bytes)
}

pub fn resample_stereo_wav(
    interleaved_f32: &[f32],
    source_rate: u32,
    target_frames: u64,
) -> Result<Vec<u8>> {
    ensure!(
        (8000..=192000).contains(&source_rate),
        "unsupported audio sample rate {source_rate}"
    );
    ensure!(
        target_frames > 0 && target_frames <= 48000 * 600,
        "invalid target audio sample count"
    );
    ensure!(
        interleaved_f32.len() % 2 == 0,
        "interleaved stereo audio must have even sample count"
    );
    let src_frames = interleaved_f32.len() / 2;
    let out_len = usize::try_from(target_frames)?;
    let mut pcm = vec![[0.0f32; 2]; out_len];
    if src_frames > 0 {
        if source_rate == 48000 {
            for (dst, pair) in pcm.iter_mut().zip(interleaved_f32.chunks_exact(2)) {
                ensure!(
                    pair[0].is_finite() && pair[1].is_finite(),
                    "non-finite audio sample"
                );
                *dst = [pair[0], pair[1]];
            }
        } else {
            let ratio = source_rate as f64 / 48000.0;
            let last = src_frames - 1;
            for (i, dst) in pcm.iter_mut().enumerate() {
                let pos = i as f64 * ratio;
                let idx = pos.floor() as usize;
                if idx >= src_frames {
                    break;
                }
                let next = (idx + 1).min(last);
                let frac = (pos - idx as f64) as f32;
                let a = [interleaved_f32[idx * 2], interleaved_f32[idx * 2 + 1]];
                let b = [interleaved_f32[next * 2], interleaved_f32[next * 2 + 1]];
                ensure!(
                    a[0].is_finite() && a[1].is_finite() && b[0].is_finite() && b[1].is_finite(),
                    "non-finite audio sample"
                );
                *dst = [a[0] + (b[0] - a[0]) * frac, a[1] + (b[1] - a[1]) * frac];
            }
        }
    }
    wav(&pcm)
}

pub fn validate_wav(bytes: &[u8], samples: u64) -> Result<()> {
    ensure!(
        bytes.len() as u64 == 44 + samples * 4,
        "wrong PCM sample count"
    );
    let expected = wav(&[])?;
    ensure!(
        bytes[..4] == expected[..4]
            && bytes[8..40] == expected[8..40]
            && u32::from_le_bytes(bytes[4..8].try_into()?) as u64 == 36 + samples * 4
            && u32::from_le_bytes(bytes[40..44].try_into()?) as u64 == samples * 4,
        "bad 48 kHz stereo PCM WAV header"
    );
    Ok(())
}

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Hears twice a second how many bytes an encoder has written so far. They
/// grow while it works. An error stops it.
pub type Watch<'a> = &'a mut dyn FnMut(u64) -> Result<()>;

fn written(work: &Path) -> u64 {
    let files = fs::read_dir(work).into_iter().flatten().flatten();
    files
        .filter_map(|f| f.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

fn invoke(
    mut command: Command,
    settings: Option<&Value>,
    work: &Path,
    label: &str,
    watch: Watch,
) -> Result<String> {
    let report = work.join("adapter.log");
    let errors = work.join("adapter.err");
    // Windows starts no program in a folder of 260 characters or more. Only the
    // encoder of macOS writes to its current folder.
    let home = if cfg!(windows) { project::canonical(pack::root())? } else { work.to_owned() };
    let mut child = command
        .current_dir(home)
        .stdout(fs::File::create(&report)?)
        .stderr(fs::File::create(&errors)?)
        .stdin(if settings.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .spawn()
        .map_err(|error| {
            let program = command.get_program().to_string_lossy();
            let known = match label {
                "ffmpeg" | "ffprobe" if error.kind() == std::io::ErrorKind::NotFound => ". Install FFmpeg, which has both ffmpeg and ffprobe, so that PATH finds them, or name the programs in ENGINE_FFMPEG and ENGINE_FFPROBE",
                _ => "",
            };
            let told = format!("{label} is unavailable, because {program} did not start{known}. Master files are intact");
            anyhow::Error::new(error).context(told)
        })?;
    if let Some(v) = settings {
        child
            .stdin
            .take()
            .context("encoder stdin unavailable")?
            .write_all(&serde_json::to_vec(v)?)?;
    }
    let start = Instant::now();
    let mut asked = start;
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
        if asked.elapsed() > Duration::from_millis(500) {
            asked = Instant::now();
            if let Err(stopped) = watch(written(work)) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(stopped);
            }
        }
        thread::sleep(Duration::from_millis(20));
    }
}

pub struct ClipSpec<'a> {
    pub input_dir: &'a Path,
    pub format: &'a str,
    pub adapter: Option<&'a str>,
    pub width: u32,
    pub height: u32,
    pub source_width: u32,
    pub source_height: u32,
    pub frames: usize,
    pub start: u32,
    pub fps: [u32; 2],
    pub audio_samples: Option<u64>,
}

/// The numbered frames as FFmpeg reads them. A `%` in a folder's name must not
/// count as one more number.
fn frame_pattern(dir: &Path) -> PathBuf {
    match dir.to_str() {
        Some(name) if name.contains('%') => PathBuf::from(name.replace('%', "%%")),
        _ => dir.to_owned(),
    }
    .join("png/%06d.png")
}

fn external(work: &Path, spec: &ClipSpec<'_>, watch: Watch) -> Result<Value> {
    let [p, q] = spec.fps;
    let fmt = spec.format;
    let width = spec.width;
    let height = spec.height;
    let has_audio = spec.audio_samples.is_some();
    let ffmpeg = std::env::var_os("ENGINE_FFMPEG").unwrap_or_else(|| "ffmpeg".into());
    let ffprobe = std::env::var_os("ENGINE_FFPROBE").unwrap_or_else(|| "ffprobe".into());
    let mut preflight = Command::new(&ffprobe);
    preflight.arg("-version");
    invoke(preflight, None, work, "ffprobe", watch)?;
    let mut capabilities = Command::new(&ffmpeg);
    capabilities.args(["-hide_banner", "-encoders"]);
    let codecs = invoke(capabilities, None, work, "ffmpeg", watch)?;
    let (video, audio) = if fmt == "mp4" {
        ("libx264", "aac")
    } else {
        ("libvpx-vp9", "libopus")
    };
    ensure!(
        codecs.contains(video) && (!has_audio || codecs.contains(audio)),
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
        &spec.start.to_string(),
        "-i",
    ])
    .arg(frame_pattern(spec.input_dir));
    if has_audio {
        cmd.arg("-i")
            .arg(spec.input_dir.join("mix.wav"))
            .args(["-c:a", audio, "-ar", "48000", "-b:a", "192k"]);
    }
    cmd.args([
        "-frames:v",
        &spec.frames.to_string(),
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
    let movie = work.join(format!("delivery.{fmt}"));
    cmd.arg(&movie);
    invoke(cmd, None, work, "ffmpeg", watch)?;
    let mut probe = Command::new(ffprobe);
    probe.args([
        "-v",
        "error",
        "-count_frames",
        "-show_entries",
        "stream=width,height,codec_name,codec_type,nb_read_frames,channels,sample_rate,duration:format=duration",
        "-of",
        "json",
    ])
    .arg(&movie);
    let report: Value = serde_json::from_str(&invoke(probe, None, work, "ffprobe", watch)?)?;
    let streams = report["streams"].as_array().context("no encoded streams")?;
    let stream = streams
        .iter()
        .find(|v| v["codec_type"] == "video")
        .context("video missing")?;
    let decoded = stream.text("nb_read_frames")?.parse::<usize>()?;
    let seconds = report["format"].text("duration")?.parse::<f64>()?;
    ensure!(
        decoded == spec.frames && stream["width"] == width && stream["height"] == height,
        "bad decoded frame count or extent"
    );
    let mut samples = None;
    if has_audio {
        let sound = streams
            .iter()
            .find(|v| v["codec_type"] == "audio")
            .context("audio missing")?;
        ensure!(
            sound["sample_rate"] == "48000" && sound["channels"] == 2,
            "bad audio layout"
        );
        let mut decode = Command::new(ffmpeg);
        decode.args(["-nostdin", "-hide_banner", "-v", "error", "-n", "-i"]).arg(&movie).args([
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
        ])
        .arg(work.join("decoded.raw"));
        invoke(decode, None, work, "ffmpeg audio decoder", watch)?;
        samples = Some(fs::metadata(work.join("decoded.raw"))?.len() / 4);
    }
    Ok(json!({
        "format": fmt,
        "adapter": "ffmpeg",
        "decoded": decoded,
        "video": video,
        "audio": has_audio.then_some(audio),
        "width": stream["width"],
        "height": stream["height"],
        "sampleRate": samples.map(|_| 48000),
        "channels": samples.map(|_| 2),
        "delayCompensation": samples.map(|_| "FFmpeg demux and PCM decode"),
        "seconds": seconds,
        "samples": samples,
        "colors": "BT.709 primaries, sRGB transfer, limited YUV",
        "probe": report
    }))
}

/// Whether an earlier movie can make way for a new one. On Windows a player that
/// shows it mostly keeps it from that, which nobody should hear only after a long
/// encoding.
fn replaceable(dest: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const DELETE: u32 = 0x0001_0000;
        match fs::OpenOptions::new().access_mode(DELETE).open(dest) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e).with_context(|| kept(dest)),
            _ => {}
        }
    }
    let _ = dest;
    Ok(())
}

fn kept(dest: &Path) -> String {
    format!(
        "{} cannot be replaced. If another program shows it, close it there and encode again. Masters are intact",
        dest.display()
    )
}

/// `watch` is called twice a second while an encoder runs. An error from it
/// stops the encoder.
pub fn encode_clip(
    db: &Db,
    spec: &ClipSpec<'_>,
    dest: &Path,
    watch: Watch,
    active: impl FnOnce() -> Result<()>,
) -> Result<Value> {
    let fmt = spec.format;
    ensure!(matches!(fmt, "webm" | "mp4"), "choose webm or mp4");
    ensure!(spec.frames >= 2, "video clip requires at least 2 frames");
    ensure!(
        spec.width >= 64
            && spec.height >= 64
            && spec.source_width >= 64
            && spec.source_height >= 64,
        "video dimensions must be at least 64x64"
    );
    if fmt == "mp4" {
        ensure!(
            spec.width % 2 == 0 && spec.height % 2 == 0,
            "mp4 encoding requires even width and height"
        );
    }
    let [p, q] = spec.fps;
    ensure!(p > 0 && q > 0, "invalid video frame rate");
    replaceable(dest)?;
    let default = if fmt == "webm" {
        "webcodecs"
    } else if cfg!(target_os = "macos") && std::env::var_os("ENGINE_FFMPEG").is_none() {
        "avfoundation"
    } else {
        "ffmpeg"
    };
    let adapter = spec.adapter.unwrap_or(default);
    let work = Scratch(project::local(
        &db.root,
        &format!(".engine/work/{}", store::token(&db.sql, "encode")?),
    )?);
    store::private_dir(&work.0)?;
    let frame_seconds = q as f64 / p as f64;
    let duration = spec.frames as f64 * frame_seconds;
    let samples = spec.audio_samples.unwrap_or(0);
    let has_audio = spec.audio_samples.is_some();
    if has_audio {
        let wav_path = spec.input_dir.join("mix.wav");
        let wav_bytes = fs::read(&wav_path).context("missing mix.wav for audio encoding")?;
        validate_wav(&wav_bytes, samples)?;
    }
    let settings = json!({
        "frames": spec.frames,
        "start": spec.start,
        "width": spec.width,
        "height": spec.height,
        "sourceWidth": spec.source_width,
        "sourceHeight": spec.source_height,
        "fps": [p, q],
        "audio": has_audio,
        "samples": samples
    });
    let mut report = match adapter {
        "webcodecs" => {
            ensure!(fmt == "webm", "the WebCodecs adapter supports WebM");
            let mut cmd = crate::browser::command()?;
            cmd.arg(
                crate::project::canonical(pack::root())?.join("tests/runtime/cinema-encode.mjs"),
            )
            .arg(spec.input_dir)
            .arg(&work.0);
            let value: Value = serde_json::from_str(&invoke(
                cmd,
                Some(&settings),
                &work.0,
                "WebCodecs",
                watch,
            )?)?;
            ensure!(value["ok"] == true, "delivery decoder rejected video");
            value
        }
        #[cfg(target_os = "macos")]
        "avfoundation" => {
            ensure!(fmt == "mp4", "the AVFoundation adapter supports MP4");
            let script = work.0.join("delivery.swift");
            fs::write(&script, include_bytes!("clip/mp4.swift"))?;
            let mut cmd = Command::new("/usr/bin/swift");
            cmd.args([
                "-swift-version",
                "5",
                "-suppress-warnings",
                "-module-cache-path",
            ])
            .arg(work.0.join("modules"))
            .arg(&script)
            .arg(spec.input_dir.join("png"));
            if has_audio {
                cmd.arg(spec.input_dir.join("mix.wav"));
            }
            let value: Value = serde_json::from_str(&invoke(
                cmd,
                Some(&settings),
                &work.0,
                "AVFoundation",
                watch,
            )?)?;
            ensure!(value["ok"] == true, "AVFoundation rejected video");
            value
        }
        "ffmpeg" => external(&work.0, spec, watch)?,
        _ => bail!(
            "unsupported encoder. Choose webcodecs, avfoundation on macOS or ffmpeg. Masters are intact"
        ),
    };
    ensure!(
        report["decoded"] == spec.frames
            && report["width"] == spec.width
            && report["height"] == spec.height,
        "delivery decoder rejected frame count or extent"
    );
    if has_audio {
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
            &spec.input_dir.join("mix.wav"),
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
    active()?;
    fs::rename(src, dest).with_context(|| kept(dest))?;
    report["fps"] = json!(spec.fps);
    report["verified"] = json!(true);
    Ok(report)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    #[test]
    fn an_encoder_starts_in_a_project_with_a_long_path() {
        let top = std::env::temp_dir().join(format!("pe-clip-long-{}", std::process::id()));
        let work = top.join("a long name of a folder ".repeat(8).trim()).join("and one more ".repeat(8).trim());
        fs::create_dir_all(&work).unwrap();
        assert!(work.as_os_str().len() > 260);
        let mut command = Command::new("cmd");
        command.args(["/C", "echo made"]);
        assert_eq!(invoke(command, None, &work, "ffmpeg", &mut |_| Ok(())).unwrap().trim(), "made");
        let missing = invoke(Command::new("pe-no-such-encoder"), None, &work, "ffmpeg", &mut |_| Ok(())).unwrap_err();
        assert!(format!("{missing:#}").contains("Install FFmpeg"), "{missing:#}");
        fs::remove_dir_all(top).unwrap();
    }

    #[test]
    fn a_movie_that_another_program_shows_is_named_before_the_work() {
        let dir = std::env::temp_dir().join(format!("pe-clip-kept-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let movie = dir.join("delivery.mp4");
        replaceable(&movie).unwrap();
        fs::write(&movie, "movie").unwrap();
        replaceable(&movie).unwrap();
        // Others may read it, or do anything with it.
        for (share, free) in [(1, false), (7, true)] {
            let shown = fs::OpenOptions::new().read(true).share_mode(share).open(&movie).unwrap();
            let answer = replaceable(&movie).map_err(|e| format!("{e:#}"));
            assert_eq!(answer.is_ok(), free, "{answer:?}");
            assert!(answer.err().is_none_or(|e| e.contains("delivery.mp4") && e.contains("another program")));
            drop(shown);
        }
        assert_eq!(fs::read(&movie).unwrap(), b"movie");
        fs::remove_dir_all(dir).unwrap();
    }
}
