//! Remap the stable checkout parent, not its ephemeral compilation path.
//! A new stage name must not invalidate every entry in Cargo's dependency cache.
use super::*;
use std::env;

fn roots(cache: &Path) -> Result<Vec<(PathBuf, &'static str)>> {
    let home = env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let mut list = Vec::new();
    let mut add = |p: PathBuf, label| -> Result<()> {
        let p = std::path::absolute(p)?;
        for dir in [p.clone(), p.canonicalize().unwrap_or(p)] {
            if dir.parent().is_none() {
                continue;
            }
            let s = dir.to_str().context("non-UTF-8 build path")?;
            ensure!(
                !s.contains(['=', '\x1f']),
                "unsupported delimiter in build path"
            );
            if !list.iter().any(|(k, _)| k == &dir) {
                list.push((dir, label));
            }
        }
        Ok(())
    };
    if let Some(p) = &home {
        add(p.clone(), "/user")?;
    }
    for (key, folder, label) in [
        ("CARGO_HOME", ".cargo", "/cargo"),
        ("RUSTUP_HOME", ".rustup", "/rustup"),
    ] {
        if let Some(p) = env::var_os(key)
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|h| h.join(folder)))
        {
            add(p, label)?;
        }
    }
    add(
        cache.parent().context("no fork workspace")?.to_owned(),
        "/fork",
    )?;
    add(cache.to_owned(), "/build")?;
    list.sort_by_key(|(p, _)| p.as_os_str().len());
    Ok(list)
}
pub(super) fn flags(cache: &Path, wasm: bool) -> Result<String> {
    let mut args = if let Ok(encoded) = env::var("CARGO_ENCODED_RUSTFLAGS") {
        encoded
            .split('\x1f')
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect::<Vec<_>>()
    } else {
        let raw = env::var("RUSTFLAGS")
            .ok()
            .or_else(|| {
                if wasm {
                    env::var("CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS").ok()
                } else {
                    None
                }
            })
            .unwrap_or_default();
        raw.split_whitespace().map(String::from).collect()
    };
    for (root, label) in roots(cache)? {
        args.push(format!("--remap-path-prefix={}={label}", root.display()));
    }
    Ok(args.join("\x1f"))
}
pub(super) fn verify(cache: &Path, artifact: &Path) -> Result<()> {
    let data = fs::read(artifact)?;
    for (root, name) in roots(cache)? {
        let prefix = format!("{}{}", root.display(), std::path::MAIN_SEPARATOR);
        ensure!(
            !data
                .windows(prefix.len())
                .any(|chunk| chunk == prefix.as_bytes()),
            "compiler embedded a local path ({name}) in a distributable"
        );
    }
    Ok(())
}

#[test]
fn build_paths_preserve_whitespace_and_do_not_follow_the_stage() -> Result<()> {
    let root = std::env::temp_dir().join("engine fork space");
    let cache = root.join("cache");
    for wasm in [false, true] {
        let args = flags(&cache, wasm)?;
        assert!(
            args.split('\x1f')
                .any(|s| s == format!("--remap-path-prefix={}=/fork", root.display()))
        );
        assert!(
            args.split('\x1f')
                .any(|s| s == format!("--remap-path-prefix={}=/build", cache.display()))
        );
        assert!(!args.contains(".stage-"));
    }
    Ok(())
}
