//! Deterministic wire encodings. The public payload is still a normal
//! Brotli stream and its original bytes remain the content identity.
use super::{Result, Value, atomic, fs, local, sha};
use std::{
    io::Read,
    path::{Path, PathBuf},
};

pub const WIRE_FORMAT: &str = "static-v7-gzip-sha-br11-module-environment2";
const V6: &str = "static-v6-gzip-sha-br10-independent-environment2";
const V5: &str = "static-v5-gzip-sha-br10-player-geometry-ui-environment2";
const V4: &str = "static-v4-gzip-sha-br8-environment2";

pub(super) fn needs_gzip_digest(version: &Value) -> bool {
    version == WIRE_FORMAT || version == V6 || version == V5 || version == V4
}

// The explicit fallback handles only files consumed by the verified binary
// loader. A plain static host must be able to load the decoder itself.
// Keep the dictionary-free encoder for compatibility with older readers.
const MAX_DIRECT: usize = 512 * 1024 * 1024;

pub(super) fn standalone(name: &str, bytes: usize) -> bool {
    name.rsplit('/').next() != Some("transfer.wasm")
        && (32_768..=MAX_DIRECT).contains(&bytes)
        && (matches!(
            name.rsplit('.').next(),
            Some("wasm" | "act" | "mesh" | "pui" | "sky" | "mat" | "psbc")
        ) || matches!(
            name.rsplit('/').next(),
            Some("scenery.json" | "levels.json")
        ))
}

pub(super) fn direct_for(
    version: &Value,
    name: &str,
    bytes: usize,
    gzip: usize,
    br: usize,
) -> bool {
    (version == WIRE_FORMAT || version == V6) && direct(name, bytes, gzip, br)
}

pub(super) fn direct(name: &str, bytes: usize, gzip: usize, br: usize) -> bool {
    // Small independently decodable payloads also benefit bare static
    // origins where even gzip is unavailable. Avoid decoding large images
    // in script unless the transfer saving over HTTP gzip warrants it.
    let margin = if bytes <= 2_097_152 && bytes.saturating_sub(br) >= 32_768 {
        1024
    } else {
        8192
    };
    standalone(name, bytes) && gzip.saturating_sub(br) >= margin
}

fn encode(source: &[u8], quality: i32, standalone: bool) -> Result<Vec<u8>> {
    let settings = brotli::enc::BrotliEncoderParams {
        quality,
        lgwin: 22,
        size_hint: source.len(),
        use_dictionary: !standalone,
        ..Default::default()
    };
    if source.len() > PART && quality < 10 {
        return encode_parts(source, &settings, PART);
    }
    compress(source, &settings)
}

fn compress(source: &[u8], settings: &brotli::enc::BrotliEncoderParams) -> Result<Vec<u8>> {
    let mut stream = Vec::new();
    brotli::BrotliCompress(&mut &source[..], &mut stream, settings)?;
    Ok(stream)
}

/// What one thread compresses of a large file. The foundation of a city has 250 MB.
/// A part knows nothing of those before it, which costs a scene's text of 80 MB
/// 0.7 %, and four times as much with parts of 8 MB.
const PART: usize = 32 << 20;

/// One ordinary stream of parts that were compressed on their own. Their number comes
/// from the size alone, so every computer makes the same file. `compress_multi` lets a
/// part look back, but cuts a match that reaches over the joint. If a single byte is
/// left of it, no code exists for that length, and the thread panics.
fn encode_parts(
    source: &[u8],
    settings: &brotli::enc::BrotliEncoderParams,
    part: usize,
) -> Result<Vec<u8>> {
    use brotli::concat::{BroCatli, BroCatliResult};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let pieces = source
        .chunks(source.len().div_ceil(source.len().div_ceil(part)))
        .collect::<Vec<_>>();
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let next = AtomicUsize::new(0);
    let work = || {
        let mut made = Vec::new();
        while let Some((i, piece)) = {
            let i = next.fetch_add(1, Ordering::Relaxed);
            pieces.get(i).map(|piece| (i, piece))
        } {
            let settings = brotli::enc::BrotliEncoderParams {
                size_hint: piece.len(),
                appendable: true,
                catable: i > 0,
                ..settings.clone()
            };
            made.push((i, compress(piece, &settings)));
        }
        made
    };
    let mut made = std::thread::scope(|scope| {
        let hands = (0..threads.min(pieces.len()))
            .map(|_| scope.spawn(work))
            .collect::<Vec<_>>();
        hands
            .into_iter()
            .flat_map(|hand| hand.join().expect("a thread that compresses"))
            .collect::<Vec<_>>()
    });
    made.sort_by_key(|(i, _)| *i);
    let made = made
        .into_iter()
        .map(|(_, stream)| stream)
        .collect::<Result<Vec<_>>>()?;
    // Joining only moves bits. A joint needs a few bytes at most.
    let mut stream = vec![0; made.iter().map(|part| part.len() + 16).sum()];
    let (mut joined, mut bytes) = (BroCatli::new(), 0);
    for part in &made {
        let mut read = 0;
        joined.new_brotli_file();
        let state = joined.stream(part, &mut read, &mut stream, &mut bytes);
        anyhow::ensure!(
            matches!(state, BroCatliResult::NeedsMoreInput) && read == part.len(),
            "could not join the compressed parts of {} MB",
            source.len() >> 20
        );
    }
    anyhow::ensure!(
        matches!(joined.finish(&mut stream, &mut bytes), BroCatliResult::Success),
        "could not end the compressed parts of {} MB",
        source.len() >> 20
    );
    stream.truncate(bytes);
    Ok(stream)
}

pub(super) fn stream(name: &str, source: &[u8]) -> Result<Vec<u8>> {
    if name.ends_with("/player_bg.wasm") && source.len() >= 1 << 20 {
        if let Some(body) = prepared(&super::root(), source) {
            return Ok(body);
        }
        return encode_player(source, player_cache().ok().as_deref());
    }
    // Restrict the slower encoder to medium-sized startup structures.
    // Do not spend extra authoring time on already-compressed textures.
    let geometry = ["act", "mesh", "pui"].contains(&name.rsplit('.').next().unwrap_or(""));
    let dense = geometry && (131_072..=2_097_152).contains(&source.len());
    encode(
        source,
        if dense { 10 } else { 8 },
        standalone(name, source.len()),
    )
}

// One replaceable record per existing engine controller. Only the generic
// player is cached across projects, never authored or licensed assets.
fn player_cache() -> Result<PathBuf> {
    let state = super::state_root();
    anyhow::ensure!(
        fs::symlink_metadata(&state)?.is_dir(),
        "no existing controller"
    );
    let dir = local(&state, "transfer-cache")?;
    crate::store::private_dir(&dir)?;
    local(&dir, "player.bin")
}

fn cached(path: &Path, source: &[u8], prefix: &str) -> Option<Vec<u8>> {
    let info = fs::symlink_metadata(path).ok()?;
    let header = prefix.len() + 64;
    let limit = (source.len() + header) as u64;
    if !info.is_file() || info.len() <= header as u64 || info.len() > limit {
        return None;
    }
    let mut data = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_end(&mut data)
        .ok()?;
    if data.len() as u64 != info.len() || !data.starts_with(prefix.as_bytes()) {
        return None;
    }
    let encoded = data.get(header..)?;
    if sha(encoded).as_bytes() != data.get(prefix.len()..header)? {
        return None;
    }
    // A cache hit still needs to reproduce the exact input, independently
    // of any metadata in this file. Bound work and allocation by source size.
    let mut decoder = brotli::Decompressor::new(encoded, 16_384);
    let mut chunk = [0u8; 16_384];
    for part in source.chunks(chunk.len()) {
        let buf = &mut chunk[..part.len()];
        decoder.read_exact(buf).ok()?;
        if buf != part {
            return None;
        }
    }
    if decoder.read(&mut chunk[..1]).ok()? != 0 {
        return None;
    }
    Some(encoded.to_vec())
}

// A prepared player is shipped once per installation. It never enters the
// project or its export as a separate file. A local source fork, old install
// or damaged seed must take exactly the same path as a cold controller.
const SEED: &str = "target/client/player.transfer";
fn prepared(home: &Path, source: &[u8]) -> Option<Vec<u8>> {
    let path = local(home, SEED).ok()?;
    if !path.is_file() {
        return None;
    }
    cached(&path, source, &format!("{WIRE_FORMAT}\n{}\n", sha(source)))
}

/// Precompute the one generic module for a new installation. Input and
/// destination are both fixed. Project data never participates in this call.
pub fn warm_player() -> Result<Value> {
    use anyhow::ensure;
    let home = super::root();
    let player = local(&home, "target/client/player_bg.wasm")?;
    let info = fs::symlink_metadata(&player)?;
    ensure!(
        info.is_file() && (1 << 20..=MAX_DIRECT as u64).contains(&info.len()),
        "expected a 1–{} MiB WebAssembly player",
        MAX_DIRECT / (1024 * 1024)
    );
    let source = fs::read(player)?;
    ensure!(
        source.starts_with(b"\0asm\x01\0\0\0") && source.len() as u64 == info.len(),
        "invalid WebAssembly player"
    );
    let digest = sha(&source);
    let prefix = format!("{WIRE_FORMAT}\n{digest}\n");
    let (origin, stream) = if let Some(stream) = prepared(&home, &source) {
        ("installation", stream)
    } else {
        crate::store::private_dir(&super::state_root())?;
        let path = player_cache()?;
        if let Some(stream) = cached(&path, &source, &prefix) {
            ("controller", stream)
        } else {
            let stream = encode_player(&source, Some(&path))?;
            ensure!(
                cached(&path, &source, &prefix).as_ref() == Some(&stream),
                "could not verify the prepared player"
            );
            ("encoder", stream)
        }
    };
    Ok(
        serde_json::json!({"wire":WIRE_FORMAT,"origin":origin,"playerSha256":digest,"playerBytes":source.len(),
        "streamSha256":sha(&stream),"streamBytes":stream.len()}),
    )
}

fn encode_player(source: &[u8], path: Option<&Path>) -> Result<Vec<u8>> {
    let Some(path) = path else {
        return encode(source, 11, source.len() <= MAX_DIRECT);
    };
    let prefix = format!("{WIRE_FORMAT}\n{}\n", sha(source));
    if let Some(stream) = cached(path, source, &prefix) {
        return Ok(stream);
    }
    let stream = encode(source, 11, source.len() <= MAX_DIRECT)?;
    if stream.len() <= source.len() {
        let mut record = format!("{prefix}{}", sha(&stream)).into_bytes();
        record.extend_from_slice(&stream);
        // A controller can be read-only, concurrently updated or short on
        // cache space. Those conditions do not change the delivery format.
        let _ = atomic(path, record);
    }
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_generations_require_gzip_hashes() {
        assert!(needs_gzip_digest(&Value::from(V6)));
        assert!(needs_gzip_digest(&Value::from(V5)));
        assert!(needs_gzip_digest(&Value::from(WIRE_FORMAT)));
        assert!(needs_gzip_digest(&Value::from(V4)));
        assert!(!needs_gzip_digest(&Value::Null));
    }

    #[test]
    fn current_and_v6_choose_the_same_direct_routes() {
        for version in [V6, WIRE_FORMAT] {
            assert!(direct_for(
                &Value::from(version),
                "player_bg.wasm",
                1050000,
                300000,
                222000
            ));
        }
        assert!(!direct_for(
            &Value::from(V5),
            "player_bg.wasm",
            1050000,
            300000,
            222000
        ));
    }

    #[test]
    fn direct_streams_bound_resources_and_save_a_request_margin() {
        assert_eq!(MAX_DIRECT, 512 * 1024 * 1024);
        for name in ["transfer.wasm", "app-id/transfer.wasm"] {
            assert!(!standalone(name, 200_000));
            assert!(!direct(name, 200_000, 100_000, 50_000));
        }
        for ext in ["wasm", "act", "mesh", "pui", "mat", "sky", "psbc"] {
            let name = format!("app/assets/file.{ext}");
            assert!(direct(&name, 32_768, 20_000, 11_808));
            assert!(!direct(&name, 32_767, 20_000, 11_808));
            assert!(direct(&name, 128 * 1024 * 1024, 20_000, 11_808));
            assert!(direct(&name, MAX_DIRECT, 20_000, 11_808));
            assert!(!direct(&name, MAX_DIRECT + 1, 20_000, 11_808));
            assert!(!direct(&name, 2_097_153, 20_000, 11_809));
            assert!(!direct(&name, 2_097_152, 20_000, 18_977));
            assert!(direct(&name, 2_097_152, 20_000, 18_976));
        }
        for name in ["app/scenery.json", "levels.json"] {
            assert!(direct(name, 80_000, 25_000, 23_900));
            assert!(!direct(name, 55_000, 25_000, 23_900));
        }
        for name in ["player.js", "interface.mjs", "world.json", "audio.wav"] {
            assert!(!direct(name, 400_000, 100_000, 40_000));
        }
    }

    /// Records like those of a mesh for the size, and bytes that repeat across a joint.
    #[test]
    fn a_large_file_is_one_stream_made_in_parts() -> Result<()> {
        const PART: usize = 1 << 20;
        let settings = brotli::enc::BrotliEncoderParams {
            quality: 8,
            lgwin: 22,
            use_dictionary: false,
            ..Default::default()
        };
        let check = |source: &[u8]| -> Result<usize> {
            let stream = encode_parts(source, &settings, PART)?;
            let mut back = Vec::new();
            brotli::BrotliDecompress(&mut &stream[..], &mut back)?;
            assert!(back == source);
            assert_eq!(stream, encode_parts(source, &settings, PART)?, "every run makes the same");
            Ok(stream.len())
        };
        let source = (0..(3 * PART + 12_345) / 4)
            .flat_map(|i| ((i as f32 * 0.01).sin() * 100. + (i % 7) as f32).to_le_bytes())
            .collect::<Vec<_>>();
        let (parts, whole) = (check(&source)?, compress(&source, &settings)?.len());
        // Parts this small lose far more of what repeats than those of an export.
        assert!(parts < whole * 5 / 4, "{parts} {whole}");
        // Of three bytes that repeat, the first is the last of a part.
        let mut state = 12_345u32;
        let mut source = (0..4 * PART)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8 & 31
            })
            .collect::<Vec<_>>();
        for joint in [PART, 2 * PART, 3 * PART] {
            for back in (1..40).map(|i| i * 1000) {
                source.copy_within(joint - 20..joint - 2, joint + back - 20);
                source[joint + back - 2] = source[joint - 2] ^ 32;
                source.copy_within(joint - 1..joint + 2, joint + back - 1);
                source[joint + back + 2] = source[joint + 2] ^ 32;
            }
        }
        check(&source)?;
        Ok(())
    }

    #[test]
    fn direct_copy_is_the_same_standard_brotli_stream() -> Result<()> {
        let db = rusqlite::Connection::open_in_memory()?;
        let dir = std::env::temp_dir().join(crate::store::token(&db, "direct")?);
        fs::create_dir(&dir)?;
        let _clean = super::super::Staging(dir.clone());
        // A second copy outside the deflate window benefits from static
        // Brotli, even for a model made solely of high-entropy attributes.
        let mut state = 12_345u32;
        let slab = (0..65_536)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            })
            .collect::<Vec<_>>();
        let source = slab.repeat(2);
        let item = super::super::emit(&dir, "asset.mesh", &source, true)?;
        let encoded = fs::read(dir.join("asset.mesh.br"))?;
        assert_eq!(item["brotli"]["direct"], 1);
        assert_eq!(item["brotli"]["sha256"], sha(&encoded));
        let mut plain = Vec::new();
        brotli::Decompressor::new(&encoded[..], 16_384).read_to_end(&mut plain)?;
        assert_eq!(plain, source);
        let late = super::super::emit(&dir, "later.mesh", &source, false)?;
        assert!(late.get("brotli").is_none());
        Ok(())
    }

    #[test]
    fn shipped_player_must_match_verified_module_and_policy() -> Result<()> {
        let db = rusqlite::Connection::open_in_memory()?;
        let home = std::env::temp_dir().join(crate::store::token(&db, "seed")?);
        fs::create_dir(&home)?;
        let _clean = super::super::Staging(home.clone());
        let path = home.join(SEED);
        fs::create_dir_all(path.parent().unwrap())?;
        let module = b"web-assembly".repeat(4000);
        assert_eq!(prepared(&home, &module), None);
        let compressed = encode_player(&module, Some(&path))?;
        let bytes = fs::read(&path)?;
        assert_eq!(prepared(&home, &module), Some(compressed.clone()));
        assert_eq!(fs::read(&path)?, bytes);
        assert!(prepared(&home, &b"new-assembly".repeat(4000)).is_none());
        for change in [0, WIRE_FORMAT.len() + 1, bytes.len() - 1] {
            let mut bad = bytes.clone();
            bad[change] ^= 1;
            fs::write(&path, bad)?;
            assert!(prepared(&home, &module).is_none());
        }
        #[cfg(unix)]
        {
            fs::rename(&path, home.join("outside"))?;
            fs::write(home.join("outside"), &bytes)?;
            std::os::unix::fs::symlink(home.join("outside"), &path)?;
            assert!(prepared(&home, &module).is_none());
        }
        assert_eq!(encode_player(&module, None)?, compressed);
        Ok(())
    }

    #[test]
    fn corrupt_stale_and_mislabelled_entries_are_cache_misses() -> Result<()> {
        let db = rusqlite::Connection::open_in_memory()?;
        let id = crate::store::token(&db, "transfer")?;
        let temp = std::env::temp_dir().join(id);
        fs::create_dir(&temp)?;
        let _clean = super::super::Staging(temp.clone());
        let path = temp.join("player.bin");
        let source = b"portable-web-player".repeat(1600);
        let prefix = format!("{WIRE_FORMAT}\n{}\n", sha(&source));
        let stream = encode_player(&source, Some(&path))?;
        assert_eq!(encode_player(&source, None)?, stream);
        assert_eq!(cached(&path, &source, &prefix), Some(stream.clone()));
        assert_eq!(cached(&path, &source, "other-policy"), None);

        let mut damaged = fs::read(&path)?;
        *damaged.last_mut().unwrap() ^= 1;
        fs::write(&path, damaged)?;
        assert!(cached(&path, &source, &prefix).is_none());
        assert_eq!(encode_player(&source, Some(&path))?, stream);

        // All three records have valid compressed digests. Check a short
        // decode, a mismatched source of the same length and an extra byte.
        let mut wrong = source.clone();
        wrong[0] ^= 1;
        for other in [
            &source[..source.len() - 1],
            &wrong,
            &[&source[..], b"x"].concat(),
        ] {
            let body = encode(other, 8, true)?;
            let mut record = format!("{prefix}{}", sha(&body)).into_bytes();
            record.extend_from_slice(&body);
            fs::write(&path, record)?;
            assert!(cached(&path, &source, &prefix).is_none());
        }
        assert_eq!(encode_player(&source, Some(&path))?, stream);
        Ok(())
    }
}
