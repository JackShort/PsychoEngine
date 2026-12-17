//! Deterministic wire encodings. The public payload is still a normal
//! Brotli stream and its original bytes remain the content identity.
use super::{Result, Value, atomic, fs, local, sha};
use std::{
    io::Read,
    path::{Path, PathBuf},
};

pub const WIRE_FORMAT: &str = "static-v5-gzip-sha-br10-player-geometry-ui-environment2";
const V4: &str = "static-v4-gzip-sha-br8-environment2";

pub(super) fn needs_gzip_digest(version: &Value) -> bool {
    version == WIRE_FORMAT || version == V4
}

fn encode(source: &[u8], quality: i32) -> Result<Vec<u8>> {
    let settings = brotli::enc::BrotliEncoderParams {
        quality,
        lgwin: 22,
        size_hint: source.len(),
        ..Default::default()
    };
    let mut stream = Vec::new();
    brotli::BrotliCompress(&mut &source[..], &mut stream, &settings)?;
    Ok(stream)
}

pub(super) fn stream(name: &str, source: &[u8]) -> Result<Vec<u8>> {
    if name.ends_with("/player_bg.wasm") && source.len() >= 1 << 20 {
        return encode_player(source, player_cache().ok().as_deref());
    }
    // Restrict the slower encoder to medium-sized startup structures.
    // Do not spend extra authoring time on already-compressed textures.
    let geometry = ["act", "mesh", "pui"].contains(&name.rsplit('.').next().unwrap_or(""));
    let dense = geometry && (131_072..=2_097_152).contains(&source.len());
    encode(source, if dense { 10 } else { 8 })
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

fn encode_player(source: &[u8], path: Option<&Path>) -> Result<Vec<u8>> {
    let Some(path) = path else {
        return encode(source, 10);
    };
    let prefix = format!("{WIRE_FORMAT}\n{}\n", sha(source));
    if let Some(stream) = cached(path, source, &prefix) {
        return Ok(stream);
    }
    let stream = encode(source, 10)?;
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
    fn both_sealed_generations_require_gzip_hashes() {
        assert!(needs_gzip_digest(&Value::from(WIRE_FORMAT)));
        assert!(needs_gzip_digest(&Value::from(V4)));
        assert!(!needs_gzip_digest(&Value::Null));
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
            let body = encode(other, 8)?;
            let mut record = format!("{prefix}{}", sha(&body)).into_bytes();
            record.extend_from_slice(&body);
            fs::write(&path, record)?;
            assert!(cached(&path, &source, &prefix).is_none());
        }
        assert_eq!(encode_player(&source, Some(&path))?, stream);
        Ok(())
    }
}
