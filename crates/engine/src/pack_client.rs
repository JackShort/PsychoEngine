//! A matching gameplay bytecode revision does not imply matching browser bindings.
//! Inspect only the export section. Scanning code or debug strings can mistake a
//! diagnostic or an import for a callable function.
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

fn byte(src: &mut &[u8]) -> Option<u8> {
    let (&b, rest) = src.split_first()?;
    *src = rest;
    Some(b)
}

fn word(src: &mut &[u8]) -> Option<usize> {
    let mut value = 0u32;
    for i in 0..5 {
        let b = byte(src)?;
        if i == 4 && b > 15 {
            return None;
        }
        value |= u32::from(b & 0x7f) << (7 * i);
        if b < 128 {
            return Some(value as usize);
        }
    }
    None
}

fn block<'a>(src: &mut &'a [u8]) -> Option<&'a [u8]> {
    let size = word(src)?;
    let (value, rest) = src.split_at_checked(size)?;
    *src = rest;
    Some(value)
}

fn functions(wasm: &[u8]) -> Option<BTreeSet<&str>> {
    let mut input = wasm.strip_prefix(b"\0asm\x01\0\0\0")?;
    let mut found = None;
    while !input.is_empty() {
        let section = byte(&mut input)?;
        let mut payload = block(&mut input)?;
        if section != 7 {
            continue;
        }
        if found.is_some() {
            return None;
        }
        let mut names = BTreeSet::new();
        let mut exports = BTreeSet::new();
        for _ in 0..word(&mut payload)? {
            let name = std::str::from_utf8(block(&mut payload)?).ok()?;
            let kind = byte(&mut payload)?;
            word(&mut payload)?;
            if kind > 4 || !names.insert(name) {
                return None;
            }
            if kind == 0 {
                exports.insert(name);
            }
        }
        if !payload.is_empty() {
            return None;
        }
        found = Some(exports);
    }
    found
}

fn check(files: &BTreeMap<String, Vec<u8>>) -> Result<()> {
    let wasm = files
        .get("player_bg.wasm")
        .context("missing player_bg.wasm")?;
    let exports = functions(wasm).context("cannot read player_bg.wasm function exports")?;
    let glue = std::str::from_utf8(files.get("player.js").context("missing player.js")?)?;
    // Pair each capability with the module that consumes it. A smaller
    // player with no corresponding caller need not implement that feature.
    for (module, used, binding, required) in [
        (
            "runtime.mjs",
            ".pe_worker_plan(",
            "function pe_worker_plan(",
            "pe_worker_plan",
        ),
        (
            "runtime.mjs",
            ".pe_stream_capacity(",
            "function pe_stream_capacity(",
            "pe_stream_capacity",
        ),
        (
            "presentation.mjs",
            ".WebFrameClock(",
            "class WebFrameClock ",
            "webframeclock_begin",
        ),
        (
            "resolution.mjs",
            ".pe_display_settings(",
            "function pe_display_settings(",
            "pe_display_settings",
        ),
        (
            "resolution.mjs",
            ".pe_display_catalog(",
            "function pe_display_catalog(",
            "pe_display_catalog",
        ),
        (
            "presentation.mjs",
            ".pe_display_catalog(",
            "function pe_display_catalog(",
            "pe_display_catalog",
        ),
        (
            "resolution.mjs",
            ".pe_display_grid(",
            "function pe_display_grid(",
            "pe_display_grid",
        ),
        (
            "platform.mjs",
            ".GpuPolicy",
            "class GpuPolicy ",
            "gpupolicy_delay",
        ),
        (
            "audio.mjs",
            ".SoundPlayer",
            "class SoundPlayer ",
            "soundplayer_render",
        ),
    ] {
        if let Some(source) = files.get(module)
            && std::str::from_utf8(source)?.contains(used)
        {
            ensure!(
                glue.contains(&format!("export {binding}")),
                "player.js lacks the {required} binding used by {module}"
            );
            ensure!(
                exports.contains(required),
                "player_bg.wasm lacks {required} used by {module}"
            );
        }
    }
    // wasm-bindgen emits direct wasm.name(...) calls. Check only functions
    // that the supplied glue actually invokes. The exports of an optional
    // plugin may be absent on both sides.
    for tail in glue.split("wasm.").skip(1) {
        let n = tail
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'$')
            .count();
        if n != 0 && tail.as_bytes().get(n) == Some(&b'(') {
            let name = &tail[..n];
            ensure!(
                exports.contains(name),
                "player.js calls {name}, missing from player_bg.wasm"
            );
        }
    }
    Ok(())
}

pub(super) fn verify(files: &BTreeMap<String, Vec<u8>>, dir: &Path, threaded: bool) -> Result<()> {
    check(files).map_err(|why| {
        let command = if threaded { "PE_WEB_THREADS=1 scripts/wasm.sh web" } else { "scripts/wasm.sh web" };
        anyhow::anyhow!("incompatible browser player in {}: {why}. Rebuild player.js and player_bg.wasm together with {command}",dir.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> BTreeMap<String, Vec<u8>> {
        // A function export, plus a same-shaped global, in a short section.
        let mut bytes = b"\0asm\x01\0\0\0".to_vec();
        let mut entries = vec![2];
        for (kind, name) in [(0, "pe_worker_plan"), (3, "pe_display_grid")] {
            entries.push(name.len() as u8);
            entries.extend_from_slice(name.as_bytes());
            entries.extend_from_slice(&[kind, 0]);
        }
        bytes.extend_from_slice(&[7, entries.len() as u8]);
        bytes.extend(entries);
        BTreeMap::from([
            ("player_bg.wasm".into(), bytes),
            (
                "player.js".into(),
                b"export function pe_worker_plan(n){return wasm.pe_worker_plan(n)}".to_vec(),
            ),
            ("runtime.mjs".into(), b"stream.e.pe_worker_plan(n)".to_vec()),
        ])
    }

    #[test]
    fn compatible_subset_and_missing_or_stale_glue() {
        let mut files = fixture();
        check(&files).unwrap();
        files.insert("player.js".into(), b"export {}".to_vec());
        let msg = verify(&files, Path::new("target/client-threaded"), true)
            .unwrap_err()
            .to_string();
        assert!(
            msg.contains("player.js")
                && msg.contains("pe_worker_plan")
                && msg.contains("PE_WEB_THREADS=1")
        );
        files.insert(
            "player.js".into(),
            b"export function pe_worker_plan(n){wasm.removed(n)}".to_vec(),
        );
        assert!(check(&files).unwrap_err().to_string().contains("removed"));
    }

    #[test]
    fn old_display_settings_cannot_supply_the_new_catalog() {
        let mut files = fixture();
        files.insert(
            "resolution.mjs".into(),
            b"Policy.pe_display_catalog()".to_vec(),
        );
        files
            .get_mut("player.js")
            .unwrap()
            .extend_from_slice(b"\nexport function pe_display_settings() {}");
        let message = check(&files).unwrap_err().to_string();
        assert!(message.contains("player.js") && message.contains("pe_display_catalog"));
        files
            .get_mut("player.js")
            .unwrap()
            .extend_from_slice(b"\nexport function pe_display_catalog() {}");
        let message = check(&files).unwrap_err().to_string();
        assert!(message.contains("player_bg.wasm") && message.contains("pe_display_catalog"));
    }

    #[test]
    fn rejects_data_markers_and_malformed_or_nonfunction_exports() {
        let mut files = fixture();
        files.insert(
            "resolution.mjs".into(),
            b"Policy.pe_display_grid()".to_vec(),
        );
        files
            .get_mut("player.js")
            .unwrap()
            .extend_from_slice(b"\nexport function pe_display_grid() {}");
        assert!(
            check(&files)
                .unwrap_err()
                .to_string()
                .contains("player_bg.wasm lacks pe_display_grid")
        );
        let bytes = files.get_mut("player_bg.wasm").unwrap();
        bytes[8] = 0;
        assert!(functions(bytes).is_none());
        bytes[8] = 7;
        for end in 0..bytes.len() {
            assert!(functions(&bytes[..end]).is_none());
        }
        bytes.extend_from_slice(&[0, 255, 255, 255, 255, 16]);
        assert!(functions(bytes).is_none());
    }
}
