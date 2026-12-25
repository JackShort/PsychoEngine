//! Compile-time engine version resolver.
//! Honors `PSYCHOENGINE_BUILD_VERSION` when stamped by release tooling (e.g. for
//! non-mutating `--dry-run` rehearsals of a bumped version) and falls back to
//! `CARGO_PKG_VERSION` for normal builds.

fn is_numeric_ident(s: &str) -> bool {
    !s.is_empty()
        && s.bytes().all(|b| b.is_ascii_digit())
        && (s.len() == 1 || !s.starts_with('0'))
}

fn is_prerelease_ident(s: &str) -> bool {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return false;
    }
    if s.bytes().all(|b| b.is_ascii_digit()) {
        return is_numeric_ident(s);
    }
    true
}

fn valid_semver(v: &str) -> bool {
    if v.is_empty() || v.len() > 80 {
        return false;
    }
    let (core, pre) = match v.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (v, None),
    };
    let mut parts = core.split('.');
    let Some(major) = parts.next() else {
        return false;
    };
    let Some(minor) = parts.next() else {
        return false;
    };
    let Some(patch) = parts.next() else {
        return false;
    };
    if parts.next().is_some()
        || !is_numeric_ident(major)
        || !is_numeric_ident(minor)
        || !is_numeric_ident(patch)
    {
        return false;
    }
    if let Some(pre) = pre
        && (pre.is_empty() || !pre.split('.').all(is_prerelease_ident))
    {
        return false;
    }
    true
}

fn main() {
    println!("cargo:rerun-if-env-changed=PSYCHOENGINE_BUILD_VERSION");
    let raw = std::env::var("PSYCHOENGINE_BUILD_VERSION")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let version = match raw {
        Some(v) => {
            let clean = v.strip_prefix('v').unwrap_or(&v);
            assert!(
                valid_semver(clean),
                "PSYCHOENGINE_BUILD_VERSION must be a valid SemVer release (e.g. 0.3.0 or 0.3.0-rc.1), got: {v:?}"
            );
            clean.to_string()
        }
        None => std::env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION must be set by Cargo"),
    };
    println!("cargo:rustc-env=PSYCHOENGINE_VERSION={version}");
    // Windows reads the main thread's stack size from the executable. MSVC's
    // linker reserves 1 MiB, GNU ld 2 and Zig 16, where macOS and Linux give 8.
    // scripts/release_env.py checks the finished file.
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        let msvc = std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "msvc");
        let flag = if msvc { "/STACK:8388608" } else { "-Wl,--stack,8388608" };
        println!("cargo:rustc-link-arg-bins={flag}");
        if msvc {
            // The same heap as the player.
            let desktop = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).with_file_name("desktop");
            let manifest = desktop.join("player.manifest");
            println!("cargo:rerun-if-changed={}", manifest.display());
            for arg in ["/MANIFEST:EMBED", "/MANIFESTUAC:NO", &format!("/MANIFESTINPUT:{}", manifest.display())] {
                println!("cargo:rustc-link-arg-bins={arg}");
            }
        }
    }
}
