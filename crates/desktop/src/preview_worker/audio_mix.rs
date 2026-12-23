//! Deterministic offline 48 kHz stereo PCM16 WAV rendering for clip previews.
//! Reuses `crate::audio::{engine, mixer, graphs, occlusion}` with an exact
//! sample clock (512-sample guard window, 800 samples per 60 Hz tick).
use super::ProgressTracker;
use crate::audio::{
    engine::Engine,
    mixer::{Library, Mixer, audio_config, clamp, heard, vector},
    occlusion::Occlusion,
};
use crate::bundle::Res;
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

pub const SAMPLE_RATE: u32 = 48_000;
/// Scheduling guard matching `tests/runtime/cinema-mix.mjs`. As whole blocks of 256 samples it
/// keeps voices that move on the steps they have in `audio.render`.
/// Because `GUARD > 128` (Engine::QUANTUM), every tick's events stay strictly
/// ahead of `engine.frame` as we step tick-by-tick, guaranteeing zero drift.
pub const GUARD_SAMPLES: u64 = 512;
pub const SAMPLES_PER_TICK: u64 = 800;

/// Build the 44-byte RIFF/WAVE PCM16 48 kHz stereo header for `samples` stereo frames.
pub fn wav_header(samples: u64) -> Res<[u8; 44]> {
    let data_bytes = samples
        .checked_mul(4)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or("WAV audio exceeds 4 GiB limit")?;
    let riff_size = data_bytes
        .checked_add(36)
        .ok_or("WAV header size overflow")?;
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&riff_size.to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    h[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM format
    h[22..24].copy_from_slice(&2u16.to_le_bytes()); // stereo
    h[24..28].copy_from_slice(&SAMPLE_RATE.to_le_bytes()); // 48000 Hz
    h[28..32].copy_from_slice(&(SAMPLE_RATE * 4).to_le_bytes()); // 192000 byte/s
    h[32..34].copy_from_slice(&4u16.to_le_bytes()); // block align
    h[34..36].copy_from_slice(&16u16.to_le_bytes()); // 16 bits/sample
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    Ok(h)
}

/// Encode interleaved stereo `f32` samples (`samples * 2` floats) to an exact
/// `44 + samples * 4` byte RIFF/WAVE buffer, returning `(wav, peak, rms, clipped)`.
pub fn encode_wav_pcm16(interleaved: &[f32]) -> Res<(Vec<u8>, f64, f64, u64)> {
    if !interleaved.len().is_multiple_of(2) {
        return Err("Interleaved stereo audio must have even sample count".into());
    }
    let samples = (interleaved.len() / 2) as u64;
    let header = wav_header(samples)?;
    let mut wav = Vec::with_capacity(44 + (samples as usize) * 4);
    wav.extend_from_slice(&header);

    let mut peak = 0.0f64;
    let mut sum_sq = 0.0f64;
    let mut clipped = 0u64;
    for &v in interleaved {
        if !v.is_finite() {
            return Err("nonfinite PCM output".into());
        }
        let vf = f64::from(v);
        let av = vf.abs();
        if av > peak {
            peak = av;
        }
        if av > 1.0 {
            clipped += 1;
        }
        sum_sq += vf * vf;
        let q = (vf * 32768.0).round().clamp(-32768.0, 32767.0) as i16;
        wav.extend_from_slice(&q.to_le_bytes());
    }
    let rms = if interleaved.is_empty() {
        0.0
    } else {
        (sum_sq / interleaved.len() as f64).sqrt()
    };
    Ok((wav, peak, rms, clipped))
}

/// Render a clip's deterministic 48 kHz stereo soundtrack from `game` replayed
/// with preroll, returning `(wav_bytes, audio_report)`.
#[allow(clippy::too_many_arguments)]
pub fn render_clip_audio(
    game: &mut render::Game,
    opening: &str,
    recording: Option<&Value>,
    world: &Value,
    presentation: &Value,
    library: Library,
    camera_spec: &Value,
    clip_tick: u32,
    audio_samples: u64,
    cancelled: &AtomicBool,
    progress: &ProgressTracker,
    mut replay_to: impl FnMut(&mut render::Game, &str, Option<&Value>, u32) -> Res<()>,
    mut resolve_lens: impl FnMut(&render::Game, &Value) -> Res<Value>,
) -> Res<(Vec<u8>, Value)> {
    if audio_samples == 0 || audio_samples > u64::from(SAMPLE_RATE) * 600 {
        return Err("Invalid audio sample count".into());
    }
    let preroll_ticks = if clip_tick <= 1800 { clip_tick } else { 300 };
    let base_tick = clip_tick - preroll_ticks;
    let offset = u64::from(preroll_ticks) * SAMPLES_PER_TICK;
    let total_samples = offset
        .checked_add(audio_samples)
        .ok_or("Audio sample range overflow")?;
    let target_end_tick = clip_tick.saturating_add(audio_samples.div_ceil(SAMPLES_PER_TICK) as u32);
    let max_tick = recording
        .and_then(|r| r["ticks"].as_u64())
        .map_or(target_end_tick, |rt| target_end_tick.min(rt as u32));

    replay_to(game, opening, recording, base_tick)?;

    let config = audio_config(&world["game"]["play"]["audio"], &presentation["audio"]);
    let reverb = clamp(config["reverb"].as_f64().unwrap_or(0.19), 0., 1.) as f32;
    let prefs = json!({
        "sound": true,
        "volume": 0.82,
        "ambient": 1.0,
        "music": 1.0,
        "effects": 1.0,
        "ui": 1.0,
        "dialogue": 1.0,
    });
    let engine = Arc::new(Mutex::new(Engine::new(f64::from(SAMPLE_RATE), reverb)));
    let mut mixer = Mixer::new(
        config,
        prefs,
        engine.clone(),
        library,
        &world["game"]["play"]["plugins"],
        &world["game"]["budgets"],
    );
    mixer.preload();
    mixer.wait_ready()?;
    let mut occlusion = mixer.take_occlusion().and_then(|cfg| Occlusion::open(&cfg));
    mixer.offline_start(base_tick, GUARD_SAMPLES);

    // Advance event cursor past ticks prior to `base_tick`.
    let mut event_cursor = 0usize;
    if base_tick > 0 {
        let prior: Value = serde_json::from_str(&game.events(0)).unwrap_or(Value::Null);
        if let Some(arr) = prior.as_array() {
            for ev in arr {
                if ev["tick"].as_u64().unwrap_or(0) >= u64::from(base_tick) {
                    break;
                }
                event_cursor += 1;
            }
        }
    }

    let need_frames = GUARD_SAMPLES + total_samples;
    let window_start = GUARD_SAMPLES + offset;
    let window_end = window_start + audio_samples;
    let mut output_pcm = Vec::with_capacity((audio_samples as usize) * 2);
    let mut rendered_frames = 0u64;
    let mut scratch = Vec::<f32>::new();
    let mut listener_count = 0u64;

    let drain_frames = |count: u64,
                            rendered: &mut u64,
                            out: &mut Vec<f32>,
                            buf: &mut Vec<f32>| {
        if count == 0 {
            return;
        }
        let n = count as usize;
        buf.resize(n * 2, 0.0);
        engine.lock().unwrap_or_else(|p| p.into_inner()).render(buf, 2);
        let seg_start = *rendered;
        let seg_end = seg_start + count;
        let copy_lo = seg_start.max(window_start);
        let copy_hi = seg_end.min(window_end);
        if copy_hi > copy_lo {
            let from = ((copy_lo - seg_start) as usize) * 2;
            let to = ((copy_hi - seg_start) as usize) * 2;
            out.extend_from_slice(&buf[from..to]);
        }
        *rendered = seg_end;
    };

    let span_ticks = u64::from(max_tick.saturating_sub(base_tick)).max(1);
    let mut last_progress = std::time::Instant::now();

    for t in base_tick..=max_tick {
        if cancelled.load(Ordering::Acquire) {
            return Err("Capture cancelled".into());
        }
        if last_progress.elapsed() >= std::time::Duration::from_millis(250) {
            progress.step_phase(
                "audio",
                Some(u64::from(t - base_tick)),
                Some(span_ticks),
            );
            last_progress = std::time::Instant::now();
        }
        if t > base_tick {
            game.advance(1)?;
            if game.tick() != t {
                break;
            }
        }
        let lens = resolve_lens(game, camera_spec)?;
        let hud: Value = serde_json::from_str(&game.hud()).unwrap_or(Value::Null);
        let tension = hud["play"]["tension"]
            .as_f64()
            .or_else(|| hud["tension"].as_f64())
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);
        let cursors = hud["play"]["soundCursors"]
            .as_object()
            .or_else(|| hud["soundCursors"].as_object());
        let mut batch: Vec<Value> = match serde_json::from_str::<Value>(&game.events(event_cursor)) {
            Ok(Value::Array(list)) => list,
            _ => Vec::new(),
        };
        event_cursor += batch.len();
        let acoustics = occlusion
            .as_mut()
            .and_then(|o| o.measure(game, vector(&lens["eye"]), &mut batch))
            .unwrap_or(Value::Null);
        if let Some(error) = occlusion.as_ref().and_then(|o| o.error.as_ref()) {
            return Err(format!("Occlusion: {error}"));
        }

        let tick_sample = u64::from(t - base_tick) * SAMPLES_PER_TICK;
        let event_frame = GUARD_SAMPLES + tick_sample;
        mixer.offline_tick(
            t,
            event_frame,
            &heard(&lens, &hud["play"]["soundFrame"]),
            tension,
            cursors,
            &batch,
            &acoustics,
            t == base_tick,
        );
        listener_count += 1;

        // Advance engine by one tick (800 samples) while keeping `engine.frame`
        // strictly behind the next tick's `event_frame = GUARD + (k+1)*800`.
        let step_frames = SAMPLES_PER_TICK.min(need_frames.saturating_sub(rendered_frames));
        drain_frames(step_frames, &mut rendered_frames, &mut output_pcm, &mut scratch);
    }

    // Drain any remaining guard/tail frames to complete the exact `audio_samples` window.
    while rendered_frames < need_frames {
        if cancelled.load(Ordering::Acquire) {
            return Err("Capture cancelled".into());
        }
        let chunk = (need_frames - rendered_frames).min(4096);
        drain_frames(chunk, &mut rendered_frames, &mut output_pcm, &mut scratch);
    }

    if output_pcm.len() != (audio_samples as usize) * 2 {
        return Err(format!(
            "Incomplete audio mix: {} vs {}",
            output_pcm.len() * 2,
            audio_samples * 4
        ));
    }

    let (wav, peak, rms, clipped) = encode_wav_pcm16(&output_pcm)?;
    let mixed = mixer.offline_summary();
    let report = json!({
        "rate": SAMPLE_RATE,
        "samples": audio_samples,
        "offset": offset,
        "channels": 2,
        "layout": "L R",
        "bits": 16,
        "peak": peak,
        "clipped": clipped,
        "rms": rms,
        "events": mixed["events"],
        "cues": mixed["cues"],
        "beats": mixed["beats"],
        "voices": mixed["cues"],
        "dropped": mixed["dropped"],
        "duplicates": mixed["duplicates"],
        "stolen": mixed["stolen"],
        "late": mixed["late"],
        "maxDriftSamples": mixed["maxDriftSamples"],
        "continuous": mixed["continuous"],
        "eventCount": mixed["events"],
        "listenerCount": listener_count,
        "prerollTicks": preroll_ticks,
        "files": mixed["files"],
        "stem": "mix",
    });
    Ok((wav, report))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_and_pcm16_encoding_match_exact_48khz_stereo_spec() {
        let samples = 2400u64; // 50 ms at 48 kHz
        let mut pcm = vec![0.0f32; (samples as usize) * 2];
        for i in 0..samples as usize {
            let v = (i as f32 * 0.05).sin() * 0.5;
            pcm[i * 2] = v;
            pcm[i * 2 + 1] = -v;
        }
        let (wav, peak, rms, clipped) = encode_wav_pcm16(&pcm).unwrap();
        assert_eq!(wav.len() as u64, 44 + samples * 4);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()) as u64, 36 + samples * 4);
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(u32::from_le_bytes(wav[16..20].try_into().unwrap()), 16);
        assert_eq!(u16::from_le_bytes(wav[20..22].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 2);
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 48_000);
        assert_eq!(u32::from_le_bytes(wav[28..32].try_into().unwrap()), 192_000);
        assert_eq!(u16::from_le_bytes(wav[32..34].try_into().unwrap()), 4);
        assert_eq!(u16::from_le_bytes(wav[34..36].try_into().unwrap()), 16);
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()) as u64, samples * 4);
        assert!((peak - 0.5).abs() < 0.01);
        assert!(rms > 0.3 && rms < 0.4);
        assert_eq!(clipped, 0);
    }

    #[test]
    fn offline_mixer_renders_deterministic_nonzero_stereo_wav_with_exact_guard_timing() {
        // Construct a minimal bundle with no external WAV files (pure synth preset cue).
        let dir = std::env::temp_dir().join(format!("pe-audio-mix-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            r#"{"schema":1,"build":"mix-test","files":{}}"#,
        )
        .unwrap();
        let bundle = crate::bundle::Bundle::open(&dir).unwrap();
        let library = Library::new(&bundle);

        let engine = Arc::new(Mutex::new(Engine::new(f64::from(SAMPLE_RATE), 0.1)));
        let config = json!({"cues": {"hit": {"preset": "beep", "gain": 0.8}}});
        let prefs = json!({"sound": true, "volume": 0.82, "ambient": 1, "music": 1, "effects": 1, "ui": 1, "dialogue": 1});
        let mut mixer = Mixer::new(config, prefs, engine.clone(), library, &Value::Null, &Value::Null);
        mixer.preload();
        mixer.wait_ready().unwrap();
        mixer.offline_start(0, GUARD_SAMPLES);
        assert_eq!(mixer.offline_summary()["maxDriftSamples"], Value::Null, "nothing has started yet");

        let samples = 4800u64; // 100 ms = 6 ticks
        let need = GUARD_SAMPLES + samples;
        let mut rendered = 0u64;
        let mut out = Vec::with_capacity((samples as usize) * 2);
        let mut buf = Vec::new();
        let cam = json!({"eye": [0, 2, 5], "target": [0, 0, 0], "fov": 48, "roll": 0});
        for t in 0..6u32 {
            // The second sound arrives two ticks after its own, and the third names nothing to play.
            let events = match t {
                0 => vec![json!({"tick": 0, "kind": "audio", "detail": r#"{"cue":"hit"}"#})],
                3 => {
                    let mixed = mixer.offline_summary();
                    assert_eq!((&mixed["late"], &mixed["maxDriftSamples"]), (&json!(0), &json!(0)), "{mixed}");
                    vec![
                        json!({"tick": 1, "kind": "audio", "detail": r#"{"cue":"hit"}"#}),
                        json!({"tick": 3, "kind": "audio", "detail": r#"{"cue":"nothing"}"#}),
                    ]
                }
                _ => vec![],
            };
            let frame = GUARD_SAMPLES + u64::from(t) * SAMPLES_PER_TICK;
            mixer.offline_tick(t, frame, &cam, 0.0, None, &events, &Value::Null, t == 0);
            let step = SAMPLES_PER_TICK.min(need - rendered);
            buf.resize((step as usize) * 2, 0.0);
            engine.lock().unwrap().render(&mut buf, 2);
            let seg_start = rendered;
            let seg_end = seg_start + step;
            let lo = seg_start.max(GUARD_SAMPLES);
            let hi = seg_end.min(need);
            if hi > lo {
                out.extend_from_slice(&buf[((lo - seg_start) as usize) * 2..((hi - seg_start) as usize) * 2]);
            }
            rendered = seg_end;
        }
        let rem = need - rendered;
        buf.resize((rem as usize) * 2, 0.0);
        engine.lock().unwrap().render(&mut buf, 2);
        out.extend_from_slice(&buf);

        let (wav, peak, rms, _clipped) = encode_wav_pcm16(&out).unwrap();
        assert_eq!(wav.len() as u64, 44 + samples * 4);
        assert!(peak > 0.01, "expected audible beep cue, peak={peak}");
        assert!(rms > 0.001, "expected nonzero rms, rms={rms}");
        let mixed = mixer.offline_summary();
        let count = |key: &str| mixed[key].as_u64();
        assert_eq!((count("events"), count("cues"), count("dropped")), (Some(3), Some(2), Some(1)), "{mixed}");
        assert_eq!((count("late"), count("maxDriftSamples")), (Some(1), Some(2 * SAMPLES_PER_TICK)), "{mixed}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
