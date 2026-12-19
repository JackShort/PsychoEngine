//! Sources are synthesized and written to a private folder. No recording
//! is bundled.
use super::*;
use crate::{assets, project};
use std::{fs, path::PathBuf};

struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "engine-stream-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(path.join("assets")).unwrap();
        Self(path)
    }
    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join("assets").join(name);
        fs::write(&path, bytes).unwrap();
        path
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A plain RIFF file of signed integer PCM with `bits` per sample.
fn wav(rate: u32, channels: u16, bits: u16, frames: usize, tone: impl Fn(usize, usize) -> f64) -> Vec<u8> {
    let width = usize::from(bits / 8);
    let size = frames * usize::from(channels) * width;
    let mut out = Vec::with_capacity(44 + size);
    out.extend(b"RIFF");
    out.extend((36 + size as u32).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(channels.to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend((rate * u32::from(channels) * width as u32).to_le_bytes());
    out.extend((channels * width as u16).to_le_bytes());
    out.extend(bits.to_le_bytes());
    out.extend(b"data");
    out.extend((size as u32).to_le_bytes());
    let scale = f64::from((1u32 << (bits - 1)) - 1);
    for i in 0..frames {
        for c in 0..usize::from(channels) {
            let value = (tone(i, c) * scale).round() as i32;
            out.extend(&value.to_le_bytes()[..width]);
        }
    }
    out
}
/// Two detuned partials with a slow swell, different in each channel.
fn music(rate: u32) -> impl Fn(usize, usize) -> f64 {
    move |i, c| {
        let t = i as f64 / f64::from(rate);
        let swell = 0.55 + 0.4 * (t * 0.7).sin();
        let pitch = 220. * (1. + c as f64 * 0.5);
        swell * 0.5 * ((t * pitch * std::f64::consts::TAU).sin() + 0.4 * (t * pitch * 3.01 * std::f64::consts::TAU).sin())
    }
}
/// Signal to noise in decibels of `decoded` against `source`.
fn fidelity(source: &[i16], decoded: &[i16]) -> f64 {
    assert_eq!(source.len(), decoded.len());
    let (mut signal, mut noise) = (0f64, 0f64);
    for (a, b) in source.iter().zip(decoded) {
        signal += f64::from(*a).powi(2);
        noise += (f64::from(*a) - f64::from(*b)).powi(2);
    }
    10. * (signal / noise.max(1.)).log10()
}
fn pcm(file: &[u8]) -> Vec<i16> {
    file[44..]
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect()
}
fn message<T>(result: Result<T>) -> String {
    format!("{:#}", result.err().expect("a malformed input was accepted"))
}

#[test]
fn blocks_restart_independently_and_keep_the_exact_length() {
    for (rate, channels, frames) in [(48000, 2, 60_000), (44100, 1, 2041), (8000, 2, 1), (22050, 1, 2042)] {
        let source = wav(rate, channels, 16, frames, music(rate));
        let mut encoder = Encoder::new(usize::from(channels));
        for frame in pcm(&source).chunks_exact(usize::from(channels)) {
            encoder.push(frame).unwrap();
        }
        let cooked = encoder.finish(rate).unwrap();
        let info = parse(&cooked).unwrap().unwrap();
        assert_eq!(
            info,
            Info { channels: u64::from(channels), rate: u64::from(rate), frames: frames as u64 }
        );
        let blocks = frames.div_ceil(2041);
        assert_eq!(cooked.len(), 60 + blocks * 1024 * usize::from(channels));
        let (_, decoded) = decode(&cooked).unwrap();
        assert_eq!(decoded.len(), frames * usize::from(channels));
        // The first frame of every block is stored exactly.
        for block in 0..blocks {
            let at = block * 2041 * usize::from(channels);
            assert_eq!(decoded[at], pcm(&source)[at]);
        }
        if frames > 4000 {
            let quality = fidelity(&pcm(&source), &decoded);
            assert!(quality > 30., "{rate} Hz: {quality} dB");
            // Any block decodes alone: the player never needs earlier ones.
            let n = usize::from(channels);
            let mut alone = cooked[..60].to_vec();
            alone.extend(&cooked[60 + 7 * 1024 * n..60 + 8 * 1024 * n]);
            let riff = alone.len() as u32 - 8;
            alone[4..8].copy_from_slice(&riff.to_le_bytes());
            alone[48..52].copy_from_slice(&2041u32.to_le_bytes());
            alone[56..60].copy_from_slice(&(1024 * n as u32).to_le_bytes());
            let (_, block) = decode(&alone).unwrap();
            assert_eq!(block, decoded[7 * 2041 * n..8 * 2041 * n]);
        }
    }
    // Known codes: the arithmetic every decoder has to reproduce.
    let mut state = State { predictor: -3, index: 5 };
    let values: Vec<i32> = [7u8, 15, 0, 8, 4, 3, 12, 1]
        .into_iter()
        .map(|code| {
            state.step(code);
            state.predictor
        })
        .collect();
    assert_eq!(values, [19, -27, -21, -27, 23, 69, 13, 35]);
    assert_eq!(state.index, 21);
}

#[test]
fn a_long_recording_is_imported_from_disk_in_pieces() {
    let folder = Folder::new("long");
    // Over three minutes: longer than a whole-file sound may be.
    let source = wav(8000, 1, 16, 8000 * 200, music(8000));
    let path = folder.write("theme.wav", &source);
    let (cooked, report, digest) = import(&path, "wav", &json!({"stream":true})).unwrap();
    assert_eq!(digest, world::digest(&source));
    assert_eq!(report["frames"], 8000 * 200);
    assert_eq!(report["seconds"], 200.);
    assert_eq!(report["channels"], 1);
    assert_eq!(report["sourceBytes"], source.len());
    assert_eq!(report["encodedBytes"], cooked.len());
    assert!(cooked.len() * 3 < source.len());
    let (info, decoded) = decode(&cooked).unwrap();
    assert_eq!(info.frames, 8000 * 200);
    assert!(fidelity(&pcm(&source), &decoded) > 30.);
    assert!(budget::pcm(&source).is_err());
    assert!(message(budget::pcm(&cooked)).contains("settings.stream"));

    // A selection, a gain and a mono fold are applied while decoding.
    let stereo = wav(44100, 2, 24, 44100 * 3, |_, c| if c == 0 { 0.5 } else { -0.25 });
    let path = folder.write("pair.wav", &stereo);
    let (cooked, report, _) = import(&path, "wav", &json!({"stream":true,"start":1,"seconds":1.5,"gain":2,"mono":true})).unwrap();
    assert_eq!((report["frames"].as_u64(), report["channels"].as_u64()), (Some(66150), Some(1)));
    assert_eq!(report["peakBeforeClipping"], 0.25);
    let (_, decoded) = decode(&cooked).unwrap();
    assert!(decoded.iter().all(|v| (v - 8192).abs() <= 8), "{:?}", &decoded[..4]);
    let (cooked, report, _) = import(&path, "wav", &json!({"stream":true,"start":2.5})).unwrap();
    assert_eq!((report["frames"].as_u64(), report["channels"].as_u64()), (Some(22050), Some(2)));
    let (_, decoded) = decode(&cooked).unwrap();
    assert!(decoded.chunks_exact(2).all(|f| (f[0] - 16384).abs() <= 8 && (f[1] + 8192).abs() <= 8));
}

#[test]
fn asset_import_stores_a_stream_and_the_budget_counts_its_window() {
    let folder = Folder::new("asset");
    let source = wav(22050, 2, 16, 22050 * 190, music(22050));
    folder.write("theme.wav", &source);
    let mut p = project::template("blank").unwrap();
    let request = |settings: Value| {
        json!({"id":"theme","path":"assets/theme.wav","author":"Test","license":"Test fixture",
            "distribute":true,"settings":settings})
    };
    let plain = message(assets::import(&folder.0, &mut p, &request(json!({}))));
    assert!(plain.contains("settings.stream:true"), "{plain}");
    let wrong = request(json!({"stream":true}));
    let mut pinned = wrong.clone();
    pinned["digest"] = json!("00");
    assert!(message(assets::import(&folder.0, &mut p, &pinned)).contains("digest mismatch"));
    let r = assets::import(&folder.0, &mut p, &wrong).unwrap();
    assert_eq!(r["asset"]["format"], "wav");
    assert_eq!(r["asset"]["settings"]["cue"], "theme");
    assert_eq!(r["asset"]["settings"]["sourceDigest"], world::digest(&source));
    assert_eq!(
        r["asset"]["settings"]["stream"],
        json!({"sampleRate":22050,"frames":22050*190,"channels":2,"codec":"ima-adpcm","blockFrames":2041,"blockBytes":2048})
    );
    assert_eq!(r["report"]["seconds"], 190.);
    let asset = p.assets["theme"].clone();
    let cooked = assets::bytes(&folder.0, &asset).unwrap();
    assert_eq!(cooked.len(), asset.bytes);
    assert!(asset.bytes < 5 * 1024 * 1024);

    // As music the file loads, and only its window counts as decoded.
    let report = budget::inspect(&folder.0, &p, &json!({"music":{"file":"theme"}}));
    assert_eq!(report["verdict"], "pass", "{report}");
    assert_eq!(report["files"][0]["stream"], true);
    assert_eq!(report["files"][0]["seconds"], 190.);
    assert_eq!(report["files"][0]["decodedBytes"], 22050 * 3 * 2 * 4);
    assert_eq!(report["streamBytes"], asset.bytes);
    assert_eq!(report["limits"]["streamFileBytes"], 24 * 1024 * 1024);
    let packed = budget::packed(
        &json!({"ambient":[{"file":"theme"}]}),
        &std::collections::BTreeMap::from([("audio/theme.wav".to_string(), cooked.clone())]),
    );
    assert_eq!(packed["verdict"], "pass");
    // A one-shot cue has no streamed voice.
    let cue = budget::inspect(&folder.0, &p, &json!({"cues":{"sting":{"file":"theme"}}}));
    assert_eq!(cue["verdict"], "fail");
    assert!(cue["issues"][0]["reasons"][0].as_str().unwrap().contains("only as music or an ambient bed"));
    // A graph sample reader needs whole PCM.
    let mut bank = Bank::compile(&json!({"graphs":{"tape":{"duration":0.1,
        "nodes":[{"id":"read","type":"sample","file":"theme"}]}}}))
    .unwrap();
    assert!(budget::bind(&folder.0, &p, &mut bank).is_err());

    // A changed blob no longer matches the sealed stream description.
    let mut other = asset.clone();
    other.settings["stream"]["frames"] = json!(1);
    assert!(message(assets::bytes(&folder.0, &other)).contains("streamed audio metadata differs"));
}

/// symphonia's WAV reader panics on a sample rate of 0, and its probe starts
/// that reader at any `RIFF` near the start, so every header is walked first
/// as that reader walks it. Each hidden format chunk below sits where the
/// reader looks next and a plain walk by stated sizes would not.
#[test]
fn wave_headers_the_reader_would_panic_on_are_refused() {
    let folder = Folder::new("waves");
    let chunk = |tag: &[u8], size: u32, body: &[u8]| [tag, &size.to_le_bytes(), body].concat();
    let riff = |total: u32, body: &[u8]| [&b"RIFF"[..], &total.to_le_bytes(), b"WAVE", body].concat();
    let wave = |parts: &[&[u8]]| riff(parts.concat().len() as u32 + 4, &parts.concat());
    let pcm = |rate: u32| [&[1u8, 0, 1, 0][..], &rate.to_le_bytes(), &(rate * 2).to_le_bytes(), &[2, 0, 16, 0]].concat();
    let zero = chunk(b"fmt ", 16, &pcm(0));
    let data = chunk(b"data", 4, &[0; 4]);
    let guid = [1u8, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71];
    let extensible = [&[0xfe, 0xff, 1, 0][..], &8000u32.to_le_bytes(), &16000u32.to_le_bytes(), &[2, 0, 16, 0, 22, 0, 16, 0, 4, 0, 0, 0], &guid].concat();
    let alaw = [&[6u8, 0, 1, 0][..], &8000u32.to_le_bytes(), &8000u32.to_le_bytes(), &[1, 0, 8, 0, 24, 0]].concat();
    let adpcm = [&[0x11u8, 0, 1, 0][..], &8000u32.to_le_bytes(), &[0; 4], &[0, 1, 4, 0, 2, 0, 0xf9, 1]].concat();
    let cases: [(&str, Vec<u8>, &str); 13] = [
        ("zero.wav", wave(&[&zero, &data]), "sample rate of 0"),
        // Read by content whatever the name, after any bytes the probe skips,
        // and across the pieces the source is hashed in.
        ("zero.flac", wave(&[&zero, &data]), "sample rate of 0"),
        ("junk.mp3", [vec![0; 100], wave(&[&zero, &data])].concat(), "sample rate of 0"),
        ("seam.mp3", [vec![0; 65530], wave(&[&zero, &data])].concat(), "sample rate of 0"),
        ("padded.wav", wave(&[&chunk(b"junk", 3, b"abc\0"), &zero, &data]), "sample rate of 0"),
        // An odd list is padded twice, and an odd INFO entry once more.
        ("list.wav", wave(&[&chunk(b"LIST", 5, b"adtl\0\0x"), &zero, &data]), "sample rate of 0"),
        ("info.wav", wave(&[&chunk(b"LIST", 15, &[&b"INFO"[..], &chunk(b"INAM", 3, b"abc\0yy")].concat()), &zero, &data]), "sample rate of 0"),
        // The extensible parser reads 40 bytes, the A-law one 18 and its extra.
        ("extensible.wav", riff(100, &[&chunk(b"fmt ", 64, &[&extensible[..], &zero].concat())[..], &data].concat()), "sample rate of 0"),
        ("alaw.wav", wave(&[&chunk(b"fmt ", 18, &alaw), &chunk(b"junk", 40, &[&[0; 16][..], &zero].concat()), &data]), "sample rate of 0"),
        // A count past 32 bits wraps around to read on in a release build.
        ("wrap.wav", riff(u32::MAX, &[&chunk(b"fmt ", u32::MAX - 9, &extensible)[..], &zero, &data].concat()), "more than 4 GiB"),
        // Each INFO entry is read into memory at its stated size.
        ("entry.wav", riff(1 << 31, &chunk(b"LIST", 12 + (1 << 30), &[&b"INFO"[..], &chunk(b"INAM", 1 << 30, b"")].concat())), "past the end"),
        ("adpcm.wav", wave(&[&chunk(b"fmt ", 20, &adpcm), &data]), "ADPCM"),
        ("many.mp3", riff(4, b"").repeat(17), "more than 16 RIFF WAVE headers"),
    ];
    for (name, bytes, expected) in &cases {
        let path = folder.write(name, bytes);
        let text = message(import(&path, name.rsplit('.').next().unwrap(), &json!({})));
        assert!(text.contains(expected), "{name}: {text}");
        let text = message(crate::media::audio(bytes.clone(), name, &json!({})));
        assert!(text.contains(expected), "media {name}: {text}");
    }
    let chunks = wave(&[&chunk(b"junk", 0, b"").repeat(4097), &zero, &data]);
    assert!(message(import(&folder.write("chunks.wav", &chunks), "wav", &json!({}))).contains("more than 4096 chunks"));
    // A sound header with a list passes, wherever it starts.
    let good = wav(16000, 1, 16, 1600, music(16000));
    let list = chunk(b"LIST", 16, &[&b"INFO"[..], &chunk(b"INAM", 4, b"abcd")].concat());
    let mut listed = [&good[..12], &list, &good[12..]].concat();
    listed[4..8].copy_from_slice(&(good.len() as u32 - 8 + list.len() as u32).to_le_bytes());
    for (name, bytes) in [("good.wav", &good), ("listed.wav", &listed), ("late.wav", &[vec![0; 100], good.clone()].concat())] {
        assert!(import(&folder.write(name, bytes), "wav", &json!({})).is_ok(), "{name}");
    }
}

#[test]
fn malformed_sources_settings_and_cooked_files_are_rejected() {
    let folder = Folder::new("bad");
    let good = wav(16000, 1, 16, 16000, music(16000));
    let path = folder.write("good.wav", &good);
    for (settings, expected) in [
        (json!({"start":-1}), "settings.start must be within"),
        (json!({"seconds":0}), "settings.seconds must be within"),
        (json!({"seconds":"all"}), "settings.seconds must be a number"),
        (json!({"gain":9}), "settings.gain must be within"),
        (json!({"mono":1}), "settings.mono must be true or false"),
        (json!({"start":5}), "audio selection is empty"),
    ] {
        let text = message(import(&path, "wav", &settings));
        assert!(text.contains(expected), "{expected}: {text}");
    }
    assert!(message(import(&path, "aiff", &json!({}))).contains("WAV, FLAC, Ogg Vorbis or MP3"));
    assert!(import(&folder.0.join("assets/missing.wav"), "wav", &json!({})).is_err());
    assert!(message(import(&folder.0.join("assets"), "wav", &json!({}))).contains("regular file"));
    let surround = folder.write("surround.wav", &wav(48000, 6, 16, 4800, |_, _| 0.1));
    assert!(message(import(&surround, "wav", &json!({}))).contains("one or two channels"));
    let slow = folder.write("slow.wav", &wav(4000, 1, 16, 4000, |_, _| 0.1));
    assert!(message(import(&slow, "wav", &json!({}))).contains("8,000 to 96,000 Hz"));
    for (name, bytes) in [
        ("empty.wav", &b""[..]),
        ("text.wav", b"not a recording at all, only text"),
        ("head.wav", &good[..40]),
        ("none.wav", &good[..44]),
        ("noise.mp3", &good[100..9000]),
        ("noise.ogg", &good[100..9000]),
        ("noise.flac", &good[100..9000]),
    ] {
        let path = folder.write(name, bytes);
        let extension = name.rsplit('.').next().unwrap();
        assert!(import(&path, extension, &json!({})).is_err(), "{name}");
    }
    // Damaged sources of every length either import or fail, without a panic.
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    for round in 0..120 {
        let mut copy = good[..2000].to_vec();
        if round % 3 == 0 {
            copy.truncate(next() % copy.len());
        }
        for _ in 0..1 + next() % 4 {
            if !copy.is_empty() {
                let at = next() % copy.len().min(64);
                copy[at] = next() as u8;
            }
        }
        let path = folder.write("damaged.wav", &copy);
        if let Ok((cooked, ..)) = import(&path, "wav", &json!({})) {
            assert!(parse(&cooked).unwrap().is_some());
        }
    }

    // The 24 MiB ceiling stops the encoder and the message says what fits.
    let mut encoder = Encoder::new(2);
    encoder.out.resize(MAX_BYTES as usize - 2048, 0);
    for _ in 0..2041 {
        encoder.push(&[1, -1]).unwrap();
    }
    for _ in 0..2040 {
        encoder.push(&[1, -1]).unwrap();
    }
    assert!(message(encoder.push(&[1, -1])).contains("exceeds 24 MiB"));

    // Cooked files: every header field is checked before a block is read.
    let (cooked, ..) = import(&path_of(&folder, &good), "wav", &json!({})).unwrap();
    assert!(parse(&cooked).unwrap().is_some());
    assert!(parse(&good).unwrap().is_none());
    assert!(parse(b"RIFF").unwrap().is_none());
    let change = |at: usize, value: u8| {
        let mut copy = cooked.clone();
        copy[at] = value;
        copy
    };
    for (bytes, expected) in [
        (cooked[..60].to_vec(), "truncated streamed audio header"),
        (cooked[..cooked.len() - 1].to_vec(), "length does not match"),
        ([cooked.clone(), vec![0; 1024]].concat(), "length does not match"),
        (change(22, 3), "unsupported ADPCM layout"),
        (change(25, 0), "unsupported ADPCM layout"),
        (change(32, 1), "unsupported ADPCM layout"),
        (change(38, 0), "unsupported ADPCM layout"),
        (change(49, 0x7f), "length does not match"),
        (change(50, 1), "length does not match"),
        (change(62, 89), "invalid ADPCM block header"),
        (change(63, 1), "invalid ADPCM block header"),
    ] {
        let text = message(parse(&bytes));
        assert!(text.contains(expected), "{expected}: {text}");
    }
    for _ in 0..3000 {
        let mut copy = cooked.clone();
        let at = next() % copy.len().min(80);
        copy[at] = next() as u8;
        if next() % 5 == 0 {
            copy.truncate(next() % copy.len());
        }
        if matches!(parse(&copy), Ok(Some(_))) {
            decode(&copy).unwrap();
        }
    }
}
fn path_of(folder: &Folder, bytes: &[u8]) -> PathBuf {
    folder.write("again.wav", bytes)
}
