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
            Info {
                channels: u64::from(channels),
                rate: u64::from(rate),
                frames: frames as u64,
                codec: StreamCodec::ImaAdpcm,
                block_frames: PER_BLOCK,
            }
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
    // A one-shot cue and a graph sample reader both use the streamed file via windowed decoding.
    let cue = budget::inspect(&folder.0, &p, &json!({"cues":{"sting":{"file":"theme"}}}));
    assert_eq!(cue["verdict"], "pass", "{cue}");
    assert_eq!(cue["files"][0]["stream"], true);
    assert_eq!(cue["files"][0]["codec"], "ima-adpcm");
    assert_eq!(cue["files"][0]["decodedBytes"], 22050 * 3 * 2 * 4);
    let mut bank = Bank::compile(&json!({"graphs":{"tape":{"duration":0.1,
        "nodes":[{"id":"read","type":"sample","file":"theme"}]}}}))
    .unwrap();
    budget::bind(&folder.0, &p, &mut bank).unwrap();
    let clip = bank.clip("tape").unwrap();
    assert!(clip.levels.peak > 0.05, "streamed graph sample should render audio");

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
        (json!({"codec":"mp3"}), "settings.codec"),
        (json!({"codec":123}), "settings.codec"),
    ] {
        let text = message(import(&path, "wav", &settings));
        assert!(text.contains(expected), "{expected}: {text}");
    }
    assert!(message(import(&path, "aiff", &json!({}))).contains("WAV, FLAC, Ogg Vorbis or MP3"));
    assert!(import(&folder.0.join("assets/missing.wav"), "wav", &json!({})).is_err());
    assert!(message(import(&folder.0.join("assets"), "wav", &json!({}))).contains("regular file"));
    let nine_ch = folder.write("nine.wav", &wav(48000, 9, 16, 4800, |_, _| 0.1));
    assert!(message(import(&nine_ch, "wav", &json!({}))).contains("1 to 8 channels"));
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

/// Decode a cooked FLAC stream with symphonia's independent FLAC decoder to
/// prove strict RFC 9639 compliance.
fn symphonia_decode_flac(bytes: &[u8]) -> (u32, usize, Vec<i16>) {
    use symphonia::core::{audio::SampleBuffer, errors::Error, io::MediaSourceStream, probe::Hint};
    let mut hint = Hint::new();
    hint.with_extension("flac");
    let mss = MediaSourceStream::new(Box::new(Cursor::new(bytes.to_vec())), Default::default());
    let mut format = symphonia::default::get_probe()
        .format(&hint, mss, &Default::default(), &Default::default())
        .expect("symphonia should probe cooked FLAC")
        .format;
    let track = format.default_track().expect("FLAC track");
    let track_id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &Default::default())
        .expect("symphonia FLAC decoder");
    let mut rate = 0u32;
    let mut ch = 0usize;
    let mut out = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => panic!("symphonia FLAC packet error: {e}"),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = decoder.decode(&packet).expect("symphonia FLAC decode");
        let spec = *decoded.spec();
        rate = spec.rate;
        ch = spec.channels.count();
        let mut buf = SampleBuffer::<i16>::new(decoded.capacity() as u64, spec);
        buf.copy_interleaved_ref(decoded);
        out.extend_from_slice(buf.samples());
    }
    (rate, ch, out)
}

#[test]
fn flac_stream_is_lossless_seekable_and_standard_compliant() {
    let folder = Folder::new("flac");
    for (rate, channels, frames) in [
        (48000, 2, 60_000),
        (44100, 1, 2048),
        (8000, 2, 1),
        (22050, 1, 2049),
        (96000, 2, 4100),
    ] {
        let source = wav(rate, channels, 16, frames, music(rate));
        let path = folder.write(&format!("song-{rate}-{channels}-{frames}.wav"), &source);
        let (cooked, report, digest) =
            import(&path, "wav", &json!({"stream":true,"codec":"flac"})).unwrap();
        assert_eq!(digest, world::digest(&source));
        assert_eq!(report["codec"], "flac");
        assert_eq!(report["frames"], frames);
        assert_eq!(report["channels"], channels);
        let info = parse(&cooked).unwrap().unwrap();
        assert_eq!(
            info,
            Info {
                channels: u64::from(channels),
                rate: u64::from(rate),
                frames: frames as u64,
                codec: StreamCodec::Flac,
                block_frames: FLAC_BLOCK,
            }
        );
        let expected = pcm(&source);
        let (_, decoded) = decode(&cooked).unwrap();
        assert_eq!(decoded, expected, "FLAC must be bit-exact 16-bit lossless");
        // Verify with symphonia's independent RFC 9639 FLAC decoder.
        let (s_rate, s_ch, s_pcm) = symphonia_decode_flac(&cooked);
        assert_eq!((s_rate, s_ch), (rate, usize::from(channels)));
        assert_eq!(s_pcm, expected, "symphonia FLAC decode must match source");
        if frames > 4096 {
            // Confirm compression & far higher SNR than IMA-ADPCM.
            assert!(cooked.len() < source.len(), "FLAC should compress music");
            let (adpcm, ..) = import(&path, "wav", &json!({"stream":true,"codec":"adpcm"})).unwrap();
            let (_, adpcm_pcm) = decode(&adpcm).unwrap();
            let adpcm_snr = fidelity(&expected, &adpcm_pcm);
            let flac_snr = fidelity(&expected, &decoded);
            assert!(adpcm_snr < 60., "ADPCM SNR expected < 60 dB, got {adpcm_snr}");
            assert!(flac_snr > 96., "FLAC SNR expected > 96 dB, got {flac_snr}");
            // Single-block random seek decodes identically to the full stream.
            let asset = world::audio::codec::parse_stream(&cooked).unwrap().unwrap();
            let mut blk = Vec::new();
            let n = usize::from(channels);
            for idx in [0u32, 1, 7, 15] {
                if u64::from(idx) >= asset.info.blocks() {
                    continue;
                }
                asset.decode_block(idx, &mut blk).unwrap();
                let start = idx as usize * FLAC_BLOCK as usize * n;
                assert_eq!(&blk[..], &expected[start..start + blk.len()]);
            }
        }
    }
    // Edge signals: silence (CONSTANT), full-scale extremes, and correlated stereo (mid-side).
    let edge = wav(48000, 2, 16, 4096, |i, c| {
        if i < 2048 {
            0.0
        } else if i % 16 == 0 {
            if (i / 16) % 2 == 0 { 1.0 } else { -1.0 }
        } else {
            let base = ((i as f64) * 0.03).sin() * 0.8;
            if c == 0 { base } else { base * 0.99 }
        }
    });
    let path = folder.write("edge.wav", &edge);
    let (cooked, ..) = import(&path, "wav", &json!({"stream":true,"codec":"flac"})).unwrap();
    let expected = pcm(&edge);
    let (_, decoded) = decode(&cooked).unwrap();
    assert_eq!(decoded, expected);
    assert_eq!(symphonia_decode_flac(&cooked).2, expected);

    // Corrupted FLAC CRC / metadata is rejected before playback.
    let mut bad_crc = cooked.clone();
    let last = bad_crc.len() - 1;
    bad_crc[last] ^= 0x55;
    assert!(parse(&bad_crc).is_err());
    assert!(parse(&cooked[..20]).is_err());
}

#[test]
fn multichannel_sources_fold_deterministically_without_clipping() {
    let folder = Folder::new("surround");
    // 6-channel 5.1 layout: FL=0, FR=1, C=2, LFE=3, RL=4, RR=5.
    // Put energy on FL + C (so left > right, both positive, deterministic ratio).
    let left_heavy = wav(48000, 6, 16, 4800, |_, c| match c {
        0 => 0.8,
        2 => 0.4,
        _ => 0.0,
    });
    let p_left = folder.write("51-left.wav", &left_heavy);
    let (cooked_flac, report, _) =
        import(&p_left, "wav", &json!({"stream":true,"codec":"flac"})).unwrap();
    assert_eq!(report["channels"], 2);
    assert_eq!(report["sourceChannels"], 6);
    assert_eq!(report["folded"], true);
    let (_, stereo) = decode(&cooked_flac).unwrap();
    let l0 = stereo[200];
    let r0 = stereo[201];
    assert!(l0 > r0 && r0 > 0, "expected FL+C to be stronger on left than right: L={l0} R={r0}");
    // Deterministic fold-down must be identical across repeated imports and codecs.
    let (cooked_flac2, ..) =
        import(&p_left, "wav", &json!({"stream":true,"codec":"flac"})).unwrap();
    assert_eq!(cooked_flac, cooked_flac2);

    // Mono fold of 5.1 produces 1 channel equal to (L+R)/2.
    let (cooked_mono, m_rep, _) =
        import(&p_left, "wav", &json!({"stream":true,"codec":"flac","mono":true})).unwrap();
    assert_eq!(m_rep["channels"], 1);
    assert_eq!(m_rep["sourceChannels"], 6);
    let (_, mono) = decode(&cooked_mono).unwrap();
    assert!((i32::from(mono[100]) - (i32::from(l0) + i32::from(r0)) / 2).abs() <= 2);

    // Full-scale on all 6 or 8 channels must never clip after normalization.
    for ch in [4u16, 6, 8] {
        let hot = wav(24000, ch, 16, 2400, |_, _| 1.0);
        let p_hot = folder.write(&format!("hot-{ch}.wav"), &hot);
        let (_, rep, _) = import(&p_hot, "wav", &json!({"stream":true,"codec":"flac"})).unwrap();
        let peak = rep["peakBeforeClipping"].as_f64().unwrap();
        assert!(peak > 0.5 && peak <= 1.001, "{ch}ch peak={peak}");
        // Whole-sound media import also folds >2ch cleanly without clipping.
        let (media_wav, media_rep) = crate::media::audio(hot, "hot.wav", &json!({"fade":0})).unwrap();
        assert_eq!(media_rep["channels"], 2);
        assert_eq!(media_rep["sourceChannels"], ch);
        assert_eq!(media_rep["folded"], true);
        let m_peak = media_rep["peakBeforeClipping"].as_f64().unwrap();
        assert!(m_peak > 0.5 && m_peak <= 1.001, "media {ch}ch peak={m_peak}");
        assert!(budget::pcm(&media_wav).is_ok());
    }
}

#[test]
fn media_import_lifts_ninety_second_cap_when_streaming() {
    // 120 seconds at 8 kHz mono exceeds the 90-second whole-sound trim cap.
    let long_wav = wav(8000, 1, 16, 8000 * 120, music(8000));
    // Without settings.stream:true, requesting >90 seconds is still refused.
    assert!(crate::media::audio(long_wav.clone(), "long.wav", &json!({"seconds":120})).is_err());
    // With settings.stream:true, both ADPCM and FLAC import the full 120 seconds.
    let (adpcm, rep_a) =
        crate::media::audio(long_wav.clone(), "long.wav", &json!({"stream":true})).unwrap();
    assert_eq!(rep_a["frames"], 8000 * 120);
    assert_eq!(rep_a["seconds"], 120.);
    assert_eq!(rep_a["codec"], "ima-adpcm");
    assert_eq!(parse(&adpcm).unwrap().unwrap().frames, 8000 * 120);

    let (flac, rep_f) = crate::media::audio(
        long_wav.clone(),
        "long.wav",
        &json!({"stream":true,"codec":"flac"}),
    )
    .unwrap();
    assert_eq!(rep_f["frames"], 8000 * 120);
    assert_eq!(rep_f["seconds"], 120.);
    assert_eq!(rep_f["codec"], "flac");
    let (_, decoded) = decode(&flac).unwrap();
    assert_eq!(decoded, pcm(&long_wav));
}

#[test]
fn streamed_assets_drive_graph_samples_and_sound_cursors() {
    let folder = Folder::new("unified");
    let rate = 48000u32;
    let frames = 5000usize; // spans 3 FLAC blocks (2048 + 2048 + 904)
    let source = wav(rate, 2, 16, frames, music(rate));
    folder.write("loop.wav", &source);
    let mut p = project::template("blank").unwrap();
    assets::import(
        &folder.0,
        &mut p,
        &json!({"id":"loop_flac","path":"assets/loop.wav","author":"Test","license":"Test",
            "distribute":true,"settings":{"stream":true,"codec":"flac"}}),
    )
    .unwrap();
    assert_eq!(p.assets["loop_flac"].settings["stream"]["codec"], "flac");

    // 1. Graph `sample` node reads lossless FLAC frames across block boundaries and wraps cleanly.
    let mut bank = Bank::compile(&json!({
        "graphs":{
            "finite":{"duration":0.15,"gain":1,"fade":0,"nodes":[
                {"id":"r","type":"sample","file":"loop_flac","loop":true}
            ]},
            "live":{"continuous":true,"gain":1,"fade":0,"nodes":[
                {"id":"r","type":"sample","file":"loop_flac","loop":true}
            ]}
        }
    }))
    .unwrap();
    budget::bind(&folder.0, &p, &mut bank).unwrap();
    let inspected = bank.inspect();
    assert_eq!(inspected["samples"]["files"]["loop_flac"]["stream"], true);
    assert_eq!(inspected["samples"]["files"]["loop_flac"]["codec"], "flac");
    let clip = bank.clip("finite").unwrap();
    let expected = pcm(&source);
    // At unity rate (48 kHz -> 48 kHz), every frame must match the lossless source bit-for-bit across blocks & wrap!
    for i in 0..clip.samples.len() {
        let src_idx = (i % frames) * 2;
        let el = f32::from(expected[src_idx]) / 32768.;
        let er = f32::from(expected[src_idx + 1]) / 32768.;
        assert!(
            (clip.samples[i].x - el).abs() < 1e-6 && (clip.samples[i].y - er).abs() < 1e-6,
            "mismatch at frame {i}"
        );
    }
    // Continuous stream also plays the streamed FLAC graph identically (with gain=1, fade=0 for exact compare).
    let mut bank_live = Bank::compile(&json!({
        "graphs":{
            "live":{"continuous":true,"gain":1,"fade":0,"nodes":[
                {"id":"r","type":"sample","file":"loop_flac","loop":true}
            ]}
        }
    }))
    .unwrap();
    budget::bind(&folder.0, &p, &mut bank_live).unwrap();
    let mut stream = world::audio::Stream::new(&bank_live);
    stream
        .schedule(&[world::audio::StreamEvent {
            sample: 0,
            cue: Some("live".into()),
            ..Default::default()
        }])
        .unwrap();
    let mut rendered = stream.render(3000, false).unwrap();
    rendered.extend(stream.render(3000, false).unwrap());
    for i in 0..6000 {
        let src_idx = (i % frames) * 2;
        let el = f32::from(expected[src_idx]) / 32768.;
        let er = f32::from(expected[src_idx + 1]) / 32768.;
        assert!(
            (rendered[2 * i] - el).abs() < 1e-6 && (rendered[2 * i + 1] - er).abs() < 1e-6,
            "stream mismatch at frame {i}"
        );
    }

    // 2. Sound cursor (`Sources::new`) discovers streamed assets from project metadata.
    let mut play = world::Play::default();
    play.audio = json!({"cues":{"voice":{"file":"loop_flac"}}});
    p.game.play = Some(play);
    let sources = world::audio::Sources::new(&p);
    // Sound cursor catalog has an entry for `voice` sourced from `loop_flac`'s stream metadata.
    let debug = format!("{sources:?}");
    assert!(
        debug.contains("\"voice\"") && debug.contains("frames: 5000") && debug.contains("rate: 48000"),
        "streamed source missing from cursor catalog: {debug}"
    );

    // The exported player reconstructs its own catalog from the stripped
    // world. Exercise an actual tracked playback command on that world.
    p.scripts.insert(
        p.game.rules.clone(),
        r#"function step(f){return {sounds:[{instance:'call',cue:'voice',sourceSample:256}]}} return {step}"#.into(),
    );
    let output = folder.0.join("cooked");
    project::cook_for(&p, &folder.0, &output).unwrap();
    let exported: world::Project = project::json_file(output.join("world.json")).unwrap();
    let metadata = &exported.assets["loop_flac"].settings;
    assert_eq!(metadata["stream"], p.assets["loop_flac"].settings["stream"]);
    assert!(metadata.get("sourceDigest").is_none());
    let code = fs::read(output.join("orders.psbc")).unwrap();
    let mut run = project::run(&exported, &code, p.game.seed, 0).unwrap();
    run.advance(1).unwrap();
}
