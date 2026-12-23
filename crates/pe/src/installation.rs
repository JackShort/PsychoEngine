//! CLI-only installation selector. No service or MCP operation may run an
//! installer. The stable executable hands off to a versioned binary before
//! starting workers, opening project files or accepting the first MCP packet.
use anyhow::{Context, Result, bail, ensure};
use engine::{pack, project};
use semver::Version;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
};

const PIN: &str = ".psychoengine-version";
const RELEASE: &str = "distribution.json";
const NAME: &str = if cfg!(windows) { "pe.exe" } else { "pe" };

fn version(text: &str) -> Result<String> {
    let v = text.strip_prefix('v').unwrap_or(text);
    ensure!(
        v.len() <= 80
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')),
        "expected a release version such as 0.1.0"
    );
    let v = Version::parse(v).context("expected a release version such as 0.1.0")?;
    Ok(v.to_string())
}

fn read_small(path: &Path) -> Result<String> {
    let stat = fs::symlink_metadata(path)?;
    ensure!(
        stat.is_file() && stat.len() <= 4096,
        "invalid version file {}",
        path.display()
    );
    Ok(fs::read_to_string(path)?)
}

fn active(prefix: &Path) -> Result<(String, Option<String>)> {
    let data = read_small(&prefix.join("active"))
        .context("could not read the PsychoEngine activation record")?;
    let mut lines = data.lines();
    let current = version(lines.next().context("missing active version")?)?;
    let previous = lines
        .next()
        .filter(|s| !s.is_empty())
        .map(version)
        .transpose()?;
    ensure!(lines.next().is_none(), "invalid activation record");
    Ok((current, previous))
}

fn installation(prefix: &Path, v: &str) -> Result<PathBuf> {
    let dir = prefix.join("versions").join(version(v)?);
    ensure!(
        fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir())
            && dir.join("bin").join(NAME).is_file()
            && dir.join(RELEASE).is_file(),
        "PsychoEngine {v} is unavailable. Run pe install {v} first"
    );
    Ok(dir)
}

/// Only top-level CLI fields select a version. In particular a JSON-valued
/// --input, script source and the MCP protocol stream are game/user data.
#[derive(Default)]
struct Selection {
    session: Option<String>,
    project: Option<String>,
    stdin: Option<String>,
}

fn selectors(args: &[String], mut read: impl FnMut(&str, &str) -> Result<String>) -> Result<Selection> {
    let mut selected = Selection::default();
    let mut op = "";
    let mut words = args.iter().map(String::as_str).peekable();
    while let Some(word) = words.next() {
        let source = match word {
            "--json" | "--pretty" | "--direct" | "--no-output-schema" => continue,
            "--help" | "help" | "-h" => break,
            _ if word.starts_with("--") => {
                let flag = &word[2..];
                let (name, value) = match flag.split_once('=') {
                    Some(pair) => pair,
                    None => {
                        // Bare boolean switches can precede another flag.
                        if words.peek().is_some_and(|s| s.starts_with("--")) {
                            continue;
                        }
                        let Some(value) = words.next() else { break };
                        (flag, value)
                    }
                };
                match name {
                    "args" => Some(value),
                    "session" => {
                        selected.session = Some(value.into());
                        continue;
                    }
                    "project" => {
                        selected.project = Some(value.into());
                        continue;
                    }
                    _ => continue,
                }
            }
            _ if op.is_empty() => {
                op = word;
                continue;
            }
            "-" if !matches!(op, "script.run" | "script.submit") => Some("-"),
            _ if word.starts_with('{') => None,
            _ => {
                if matches!(op, "export" | "cook" | "dev.route" | "session.open") {
                    selected.project = Some(word.into());
                }
                continue;
            }
        };
        // Use the CLI's existing 2 MiB file/stdin limits. Do not copy
        // potentially large or private payloads into argv or the environment.
        let data = match source {
            None => serde_json::from_str::<Value>(word),
            Some(path) => {
                let text = read(op, path)?;
                let data = serde_json::from_str::<Value>(&text);
                if path == "-" {
                    selected.stdin = Some(text);
                }
                data
            }
        };
        // Leave syntax errors to the versioned CLI's regular diagnostics.
        let Ok(data) = data else { continue };
        if let Some(s) = data["session"].as_str() {
            selected.session = Some(s.to_owned());
        }
        if let Some(s) = data["project"].as_str() {
            selected.project = Some(s.to_owned());
        }
    }
    Ok(selected)
}

fn project_root(explicit: Option<&str>) -> Result<Option<PathBuf>> {
    let cwd = env::current_dir()?;
    if let Some(dir) = explicit {
        let path = cwd.join(dir);
        return Ok(path.join("game.json").is_file().then_some(path));
    }
    Ok(cwd
        .ancestors()
        .find(|dir| dir.join("game.json").is_file())
        .map(Path::to_owned))
}

fn select(route: &Selection, state: &Path, current: String) -> Result<String> {
    // A reconnect belongs to the process that originally opened the session.
    if let Some(sid) = &route.session
        && sid.starts_with("s_")
        && sid.len() <= 128
        && sid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        let link = state.join("sessions").join(format!("{sid}.json"));
        if link.is_file() {
            let info: Value = serde_json::from_slice(&fs::read(link)?)?;
            if let Some(v) = info["engineVersion"].as_str() {
                return version(v);
            }
        }
    }
    if let Ok(v) = env::var("PSYCHOENGINE_VERSION") {
        return version(&v);
    }
    if let Some(dir) = project_root(route.project.as_deref())? {
        let path = dir.join(PIN);
        if path.try_exists()? {
            return version(read_small(&path)?.trim());
        }
    }
    Ok(current)
}

const HANDOFF: &str = "__pe_dispatch_v1";
const DISPATCH: &str = "DISPATCHER";
const PROTOCOL: &str = "psychoengine.dispatch.v1";

fn file_sha(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hash = Sha256::new();
    io::copy(&mut file, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

// This small descriptor and the native binary are both members of the
// signed release. Never interpret an arbitrary path from a descriptor.
fn dispatch_digest(home: &Path, expected: &str) -> Result<Option<String>> {
    let descriptor = home.join(DISPATCH);
    if !descriptor.try_exists()? {
        return Ok(None);
    }
    let contents = read_small(&descriptor)?;
    let mut lines = contents.lines();
    ensure!(
        lines.next() == Some(PROTOCOL) && lines.next() == Some(expected),
        "unknown dispatcher protocol or wrong release"
    );
    let digest = lines.next().context("missing dispatcher checksum")?;
    ensure!(
        lines.next().is_none()
            && digest.len() == 64
            && digest.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid dispatcher record"
    );
    Ok(Some(digest.into()))
}

// Resolve the active selector only from its installed release. A legacy
// archive has no descriptor. Losing one from a v1 install is a hard failure.
fn dispatcher(prefix: &Path, current: &str) -> Result<Option<(PathBuf, String)>> {
    let home = installation(prefix, current)?;
    let manifest: Value = serde_json::from_slice(&fs::read(home.join(RELEASE))?)?;
    ensure!(
        manifest["version"] == current && manifest["schema"] == "psychoengine.distribution.v1",
        "wrong active release inventory"
    );
    let files = &manifest["files"];
    let expected = files[&format!("bin/{NAME}")]["sha256"]
        .as_str()
        .context("unlisted dispatcher")?;
    let path = home.join("bin").join(NAME);
    ensure!(
        !home.join("bin").is_symlink() && !path.is_symlink() && file_sha(&path)? == expected,
        "dispatcher checksum mismatch for PsychoEngine {current}"
    );
    let Some(digest) = dispatch_digest(&home, current)? else {
        ensure!(files.get(DISPATCH).is_none(), "missing dispatcher record");
        return Ok(None);
    };
    ensure!(
        digest == expected && files[DISPATCH]["sha256"] == file_sha(&home.join(DISPATCH))?,
        "dispatcher record does not match the active release"
    );
    Ok(Some((home, digest)))
}

fn run_child(mut cmd: Command) -> Result<Option<Value>> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(cmd.exec().into())
    }
    #[cfg(not(unix))]
    std::process::exit(cmd.status()?.code().unwrap_or(1))
}

fn unix_tools(cmd: &mut Command, args: &[String]) {
    // A minimal PATH supplied by an agent still needs the system utilities.
    if cfg!(unix) && matches!(args.first().map(String::as_str), Some("install" | "update")) {
        let mut path = env::var_os("PATH").unwrap_or_default();
        if !path.is_empty() {
            path.push(":")
        }
        path.push("/usr/bin:/bin:/usr/sbin:/sbin");
        cmd.env("PATH", path);
    }
}

/// The launcher snapshots active exactly once. The matching signed release
/// supplies the argument parser and selector. A pin may then choose a different
/// runtime. Concurrent activation cannot redirect an operation in progress.
pub fn launch(args: &mut Vec<String>) -> Result<Option<Value>> {
    let exe = env::current_exe()?;
    if !exe.file_name().is_some_and(|v| v == NAME) {
        return Ok(None);
    }
    let Some(bin) = exe.parent().filter(|p| p.ends_with("bin")) else {
        return Ok(None);
    };
    let root = bin.parent().context("missing installation root")?;
    if root.join("sdk.json").is_file() {
        return Ok(None);
    }
    let delegated = root.join(RELEASE).is_file();
    let (prefix, current) = if delegated {
        if args.first().is_none_or(|s| s != HANDOFF) {
            return Ok(None);
        }
        let prefix = env::var_os("PSYCHOENGINE_HOME")
            .map(PathBuf::from)
            .context("missing launcher")?;
        let current = engine::VERSION;
        ensure!(
            env::var("PSYCHOENGINE_DISPATCH").as_deref() == Ok(current)
                && project::canonical(installation(&prefix, current)?)? == project::canonical(&root)?,
            "incorrect dispatcher handoff"
        );
        args.remove(0);
        (prefix, current.to_string())
    } else {
        (root.to_owned(), active(root)?.0)
    };
    let prefix = prefix.as_path();
    let state = env::var_os("ENGINE_STATE")
        .map(PathBuf::from)
        .unwrap_or_else(|| prefix.join("state"));
    if !delegated {
        let undo = args.first().is_some_and(|s| s == "rollback")
            && args
                .iter()
                .skip(1)
                .all(|s| matches!(s.as_str(), "--pretty" | "--json"));
        let target = match dispatcher(prefix, &current) {
            // Coordinate even a pre-protocol rollback with current installers.
            Ok(None) if undo => return Ok(Some(rollback(prefix, &current)?)),
            Ok(target) => target,
            // Never execute a failed dispatcher to undo it.
            Err(reason) if undo => {
                let mut result = rollback(prefix, &current)?;
                result["recovered"] = json!({"version":current,"reason":reason.to_string()});
                return Ok(Some(result));
            }
            Err(e) => return Err(e),
        };
        if let Some((home, digest)) = target {
            let mut cmd = Command::new(home.join("bin").join(NAME));
            cmd.arg(HANDOFF)
                .args(args.iter())
                .env("ENGINE_HOME", &home)
                .env("ENGINE_STATE", &state)
                .env("PSYCHOENGINE_HOME", prefix)
                .env("PSYCHOENGINE_SELECTED", &current)
                .env("PSYCHOENGINE_BOOTSTRAP", engine::VERSION)
                .env("PSYCHOENGINE_DISPATCH", &current)
                .env("PSYCHOENGINE_DISPATCH_SHA256", digest);
            unix_tools(&mut cmd, args);
            return run_child(cmd);
        }
        // Releases predating the handoff protocol still work when selected
        // explicitly, including as the target of a rollback.
    }
    let verified = current.clone();
    let (selected, route) = if matches!(
        args.first().map(String::as_str),
        Some("install" | "rollback" | "update" | "pin" | "unpin" | "versions")
    ) {
        (current, Selection::default())
    } else {
        let route = selectors(args, |op, path| {
            // A named pipe is not replayable. Leave it untouched for the CLI.
            if path == "-" || Path::new(path).is_file() {
                crate::read_file(op, path)
            } else {
                Ok(String::new())
            }
        })?;
        (select(&route, &state, current)?, route)
    };
    // No second exec is necessary on the normal unpinned path. If the
    // parser consumed standard input the next stage needs its original bytes.
    if delegated && selected == verified && route.stdin.is_none() {
        return Ok(None);
    }
    let home = installation(prefix, &selected)?;
    if selected != verified {
        // A project or session can choose an older binary. Check its own
        // release inventory too, even when that CLI predates this handoff.
        dispatcher(prefix, &selected)?;
    }
    let mut cmd = Command::new(home.join("bin").join(NAME));
    cmd.args(args.iter())
        .env("ENGINE_HOME", &home)
        .env("ENGINE_STATE", state)
        .env("PSYCHOENGINE_HOME", prefix)
        .env("PSYCHOENGINE_SELECTED", &selected);
    if !delegated {
        cmd.env("PSYCHOENGINE_BOOTSTRAP", engine::VERSION)
            .env("PSYCHOENGINE_DISPATCH", engine::VERSION)
            .env_remove("PSYCHOENGINE_DISPATCH_SHA256");
        unix_tools(&mut cmd, args);
    }
    // The selector may have read a JSON request from stdin. Replay those
    // exact bytes through a pipe, then close it so the CLI observes EOF.
    // All other commands keep the original stdin, including stdio MCP.
    if let Some(input) = route.stdin {
        use std::io::Write;
        let mut child = cmd.stdin(std::process::Stdio::piped()).spawn()?;
        let sent = child
            .stdin
            .take()
            .context("missing CLI input pipe")?
            .write_all(input.as_bytes());
        let status = child.wait()?;
        if status.success() {
            sent?;
        }
        std::process::exit(status.code().unwrap_or(1));
    }
    run_child(cmd)
}
fn verify_directory(home: &Path, expected: &str) -> Result<Value> {
    let manifest: Value = serde_json::from_slice(&fs::read(home.join(RELEASE))?)?;
    ensure!(
        manifest["schema"] == "psychoengine.distribution.v1" && manifest["version"] == expected,
        "distribution metadata does not match PsychoEngine {expected}"
    );
    let files = manifest["files"]
        .as_object()
        .context("missing package inventory")?;
    for name in [
        &format!("bin/{NAME}")[..],
        "target/client/player.js",
        "target/client/player_bg.wasm",
        "web/runtime.mjs",
        "skills/psychoengine/SKILL.md",
        "docs/api.json",
        "licenses/manifest.json",
        "scripts/install.sh",
        "scripts/install.ps1",
    ] {
        ensure!(files.contains_key(name), "missing mandatory file {name}");
    }
    if let Some(digest) = dispatch_digest(home, expected)? {
        ensure!(
            files.contains_key(DISPATCH) && files[&format!("bin/{NAME}")]["sha256"] == digest,
            "dispatcher is not bound to the verified CLI"
        );
    }
    let mut total = 0u64;
    for (rel, rec) in files {
        let mut path = home.to_owned();
        for segment in rel.split('/') {
            ensure!(
                !segment.is_empty()
                    && !matches!(segment, "." | "..")
                    && !segment.contains([':', '\\']),
                "unexpected package path {rel}"
            );
            path.push(segment);
            ensure!(!path.is_symlink(), "link in distribution at {rel}");
        }
        let mut file = fs::File::open(&path).with_context(|| format!("missing {rel}"))?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && rec["bytes"] == meta.len(),
            "incorrect size for {rel}"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            ensure!(
                rec["exec"] == (meta.permissions().mode() & 0o111 != 0),
                "incorrect executable bit for {rel}"
            );
        }
        let mut hash = Sha256::new();
        total += io::copy(&mut file, &mut hash)?;
        ensure!(
            rec["sha256"] == format!("{:x}", hash.finalize()),
            "checksum mismatch for {rel}"
        );
    }
    Ok(
        json!({"verified":true,"files":files.len(),"bytes":total,"target":manifest["target"],
        "licenseStatus":manifest["licenseStatus"],"signingKey":manifest["signingKey"]}),
    )
}

pub fn doctor() -> Result<Value> {
    let home = pack::root();
    let packaged = home.join(RELEASE).is_file();
    let mut skill = home.join("skills/psychoengine/SKILL.md");
    if !skill.exists() && !packaged {
        skill = home.join("crates/engine/skills/psychoengine/SKILL.md")
    }
    let version = engine::VERSION;
    let inventory = if packaged {
        verify_directory(&home, version)?
    } else {
        Value::Null
    };
    let player = home.join("target/client/player_bg.wasm");
    let web = home.join("web/runtime.mjs");
    let player_ready =
        player.is_file() && web.is_file() && home.join("target/client/player.js").is_file();
    let mode = if packaged {
        "distribution"
    } else if home.join("sdk.json").is_file() {
        "sdk"
    } else {
        "checkout"
    };
    let mut result = json!({"name":"PsychoEngine","version":version,"api":world::ENGINE_API,
        "schema":&*engine::registry::DIGEST,"mode":mode,
        "home":home,"state":engine::service::Service::local().state,
        "inventory":inventory,"player":{"ready":player_ready,"wasm":player},
        "skill":skill.parent(),"skillReady":skill.is_file(),"mcp":{"name":"psychoengine","command":"pe","args":["mcp"]},
        "ready":player_ready && skill.is_file()});
    if mode == "checkout"
        && let Ok(exe) = env::current_exe()
    {
        result["checkout"] = checkout_freshness(&home, &exe, &player);
    }
    if let Some(dir) = project_root(None)?
        && dir.join(PIN).try_exists()?
    {
        result["projectPin"] = json!(version_pin(&dir)?);
    }
    if let Some(prefix) = env::var_os("PSYCHOENGINE_HOME").map(PathBuf::from)
        && prefix.join("active").is_file()
    {
        let (active, prior) = active(&prefix)?;
        result["active"] = json!(active);
        result["previous"] = json!(prior);
        if let (Ok(bootstrap), Ok(selector)) = (
            env::var("PSYCHOENGINE_BOOTSTRAP"),
            env::var("PSYCHOENGINE_DISPATCH"),
        ) {
            let launcher = prefix.join("bin").join(NAME);
            let sha = file_sha(&launcher)?;
            result["dispatcher"] = json!({"bootstrapVersion":bootstrap,"bootstrapSha256":sha,
                "bootstrapMatchesReceipt":read_small(&prefix.join("bootstrap.sha256")).ok().is_some_and(|s|s.trim()==sha),
                "version":selector,"runtime":version,"sha256":env::var("PSYCHOENGINE_DISPATCH_SHA256").ok()});
        } else if packaged
            && home.join(DISPATCH).is_file()
            && env::var("PSYCHOENGINE_SELECTED").as_deref() == Ok(version)
            && !prefix.join("bootstrap.sha256").try_exists()?
        {
            // A previous installer can select this runtime without replacing
            // its legacy launcher. A fresh installer adopts the new protocol.
            result["dispatcher"] = json!({"runtime":version,"adoptionRequired":true,
                "action":"Run the current verified release installer directly once"});
        }
    }
    Ok(result)
}

fn newest_source_in(root: &Path, dir: &Path, best: &mut Option<(std::time::SystemTime, String)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            if entry.file_name() == "target" {
                continue;
            }
            newest_source_in(root, &path, best);
            continue;
        }
        let tracked = path.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
            n == "Cargo.toml"
                || n == "Cargo.lock"
                || n.ends_with(".rs")
                || n.ends_with(".psy")
                || n.ends_with(".d.ts")
                || n.ends_with(".wgsl")
        });
        if !tracked {
            continue;
        }
        if let Ok(mtime) = meta.modified()
            && best.as_ref().is_none_or(|(prev, _)| mtime > *prev)
        {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            *best = Some((mtime, rel));
        }
    }
}

fn newest_plugin_source(
    plugin_dir: &Path,
    dir: &Path,
    include_manifest: bool,
    best: &mut Option<std::time::SystemTime>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let rel = path.strip_prefix(plugin_dir).unwrap_or(&path);
        let first = rel
            .components()
            .next()
            .and_then(|c| c.as_os_str().to_str())
            .unwrap_or("");
        if meta.is_dir() {
            if matches!(
                entry.file_name().to_str(),
                Some("target" | "__pycache__" | ".git")
            ) || first == "bin"
            {
                continue;
            }
            newest_plugin_source(plugin_dir, &path, include_manifest, best);
            continue;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if first == "lib" && (name.ends_with(".wasm") || name.ends_with(".wgsl")) {
            continue;
        }
        let tracked = if name == "plugin.json" {
            include_manifest
        } else {
            matches!(
                name,
                "Cargo.toml" | "README.md" | "LICENSE" | "THIRD-PARTY-NOTICES.txt"
            ) || name.ends_with(".rs")
                || name.ends_with(".c")
                || name.ends_with(".h")
                || name.ends_with(".wgsl")
                || name.ends_with(".wat")
                || name.ends_with(".py")
                || name.ends_with(".psy")
                || (matches!(first, "tests" | "cook") && name.ends_with(".json"))
        };
        if !tracked {
            continue;
        }
        if let Ok(mtime) = meta.modified()
            && best.is_none_or(|prev| mtime > prev)
        {
            *best = Some(mtime);
        }
    }
}

fn oldest_plugin_wasm(plugin_dir: &Path) -> Option<std::time::SystemTime> {
    let mut oldest: Option<std::time::SystemTime> = None;
    for sub in ["lib", "bin"] {
        let folder = plugin_dir.join(sub);
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("wasm") {
                continue;
            }
            if let Ok(meta) = fs::symlink_metadata(&path)
                && meta.is_file()
                && let Ok(mtime) = meta.modified()
                && oldest.is_none_or(|prev| mtime < prev)
            {
                oldest = Some(mtime);
            }
        }
    }
    oldest
}

fn plugin_missing_wasm(plugin_dir: &Path) -> bool {
    let Ok(raw) = fs::read(plugin_dir.join("plugin.json")) else {
        return false;
    };
    let Ok(manifest) = serde_json::from_slice::<Value>(&raw) else {
        return false;
    };
    manifest
        .pointer("/wasm/entry")
        .and_then(Value::as_str)
        .is_some_and(|entry| entry.ends_with(".wasm") && !plugin_dir.join(entry).is_file())
}

fn checkout_plugins_staleness(home: &Path, official_index_sha: &str) -> (bool, Vec<String>, bool) {
    let root_index = home.join("index.json");
    let staged_index = home.join("target/plugins/index.json");
    let index_mtime = [&staged_index, &root_index]
        .into_iter()
        .filter_map(|p| fs::metadata(p).and_then(|m| m.modified()).ok())
        .max();
    let official_pin_stale = root_index.is_file()
        && file_sha(&root_index).is_ok_and(|digest| digest != official_index_sha);
    let mut stale = Vec::new();
    let plugins_dir = home.join("plugins");
    if let Ok(entries) = fs::read_dir(&plugins_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_dir() || meta.file_type().is_symlink() {
                continue;
            }
            if !fs::symlink_metadata(path.join("plugin.json")).is_ok_and(|m| m.is_file()) {
                continue;
            }
            let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if plugin_missing_wasm(&path) {
                stale.push(id);
                continue;
            }
            if let Some(wasm_mtime) = oldest_plugin_wasm(&path) {
                let mut newest_code = None;
                newest_plugin_source(&path, &path, false, &mut newest_code);
                if newest_code.is_some_and(|src| src > wasm_mtime) {
                    stale.push(id);
                    continue;
                }
            }
            let mut newest_any = None;
            newest_plugin_source(&path, &path, true, &mut newest_any);
            if newest_any.is_some_and(|src| index_mtime.is_none_or(|idx| src > idx)) {
                stale.push(id);
            }
        }
    }
    stale.sort();
    let plugins_stale = !stale.is_empty() || official_pin_stale;
    (plugins_stale, stale, official_pin_stale)
}

fn checkout_freshness(home: &Path, binary: &Path, player: &Path) -> Value {
    checkout_freshness_with_official(home, binary, player, engine::packages::OFFICIAL.sha256)
}

fn checkout_freshness_with_official(
    home: &Path,
    binary: &Path,
    player: &Path,
    official_index_sha: &str,
) -> Value {
    let mut all_newest = None;
    for top in ["Cargo.toml", "Cargo.lock"] {
        let p = home.join(top);
        if let Ok(mtime) = fs::metadata(&p).and_then(|m| m.modified())
            && all_newest.as_ref().is_none_or(|(prev, _)| mtime > *prev)
        {
            all_newest = Some((mtime, top.to_string()));
        }
    }
    newest_source_in(home, &home.join("crates"), &mut all_newest);
    for plugin in [
        "ocean",
        "atmosphere",
        "vfx",
        "cloth",
        "fluids",
        "vegetation",
        "audio",
        "character-animation",
        "vehicles",
        "destruction",
        "crowds",
    ] {
        newest_source_in(home, &home.join("plugins").join(plugin), &mut all_newest);
    }

    let mut player_newest = None;
    if let Ok(mtime) = fs::metadata(home.join("Cargo.lock")).and_then(|m| m.modified()) {
        player_newest = Some((mtime, "Cargo.lock".to_string()));
    }
    for sub in ["player", "render", "world", "interface", "art"] {
        newest_source_in(home, &home.join("crates").join(sub), &mut player_newest);
    }
    for plugin in [
        "ocean",
        "atmosphere",
        "vfx",
        "cloth",
        "fluids",
        "vegetation",
        "audio",
        "character-animation",
        "vehicles",
        "destruction",
        "crowds",
    ] {
        newest_source_in(home, &home.join("plugins").join(plugin), &mut player_newest);
    }

    let bin_mtime = fs::metadata(binary).and_then(|m| m.modified()).ok();
    let player_mtime = fs::metadata(player).and_then(|m| m.modified()).ok();
    let binary_stale = match (bin_mtime, &all_newest) {
        (Some(b), Some((s, _))) => *s > b,
        _ => false,
    };
    let player_stale = match (player_mtime, &player_newest) {
        (Some(p), Some((s, _))) => *s > p,
        (None, Some(_)) => true,
        _ => false,
    };
    let (plugins_stale, stale_plugins, official_pin_stale) =
        checkout_plugins_staleness(home, official_index_sha);
    let mut info = json!({
        "binary": binary,
        "binaryStale": binary_stale,
        "playerStale": player_stale,
        "pluginsStale": plugins_stale,
        "stalePlugins": stale_plugins,
        "officialPinStale": official_pin_stale,
    });
    if let Some((_, rel)) = all_newest {
        info["newestSource"] = json!(rel);
    }
    if (binary_stale || player_stale) && !stale_plugins.is_empty() {
        info["action"] = json!(
            "Run ./scripts/build.sh --plugins to rebuild the checkout CLI, Wasm player, and stale local plugins"
        );
    } else if binary_stale || player_stale {
        info["action"] = json!("Run ./scripts/build.sh to rebuild the checkout CLI and Wasm player");
    } else if !stale_plugins.is_empty() {
        info["action"] = json!(
            "Run ./scripts/build.sh --plugins to rebuild and re-stage stale local plugins (or ./scripts/release.sh plugins to publish)"
        );
    } else if official_pin_stale {
        info["action"] = json!(
            "Checkout index.json differs from catalog::OFFICIAL; run ./scripts/release.sh plugins to publish and update the pin"
        );
    }
    info
}

fn version_pin(dir: &Path) -> Result<String> {
    version(read_small(&dir.join(PIN))?.trim())
}

fn managed() -> Result<PathBuf> {
    let prefix = PathBuf::from(
        env::var_os("PSYCHOENGINE_HOME")
            .context("run the installed pe command to manage versions")?,
    );
    let active = installation(&prefix, &active(&prefix)?.0)?;
    ensure!(
        project::canonical(pack::root())? == project::canonical(&active)?,
        "use the installed pe dispatcher to manage versions"
    );
    Ok(prefix)
}
fn installed(prefix: &Path) -> Result<Value> {
    let (active, previous) = active(prefix)?;
    let mut versions = vec![];
    for item in fs::read_dir(prefix.join("versions"))? {
        let v = item?.file_name().to_string_lossy().into_owned();
        if let Ok(value) = version(&v)
            && v == value
            && installation(prefix, &v).is_ok()
        {
            versions.push(Version::parse(&value)?)
        }
    }
    versions.sort();
    Ok(
        json!({"active":active,"previous":previous,"installed":versions.into_iter().map(|v|v.to_string()).collect::<Vec<_>>() }),
    )
}

// Never unlink the lock file. Ownership is a kernel lock, so an interrupted
// installer cannot leave a permanent busy marker. An older installer's
// directory lock still prevents starting a transaction.
fn activation_lock(prefix: &Path) -> Result<fs::File> {
    ensure!(
        !prefix.join(".activation").try_exists()?,
        "a legacy activation is in progress"
    );
    let path = prefix.join(".activation.lock");
    ensure!(!path.is_symlink(), "unexpected activation lock link");
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    lock.try_lock()
        .context("an installation or rollback is in progress")?;
    Ok(lock)
}

// Unix sh has no portable flock builtin. The verified native helper holds
// only the lease. Its stdin is a pipe owned by the installing shell.
#[cfg(unix)]
pub fn activation_guard() -> Result<()> {
    use std::io::{Read, Write};
    let prefix =
        PathBuf::from(env::var_os("PSYCHOENGINE_HOME").context("missing installation root")?);
    let _lock = activation_lock(&prefix)?;
    writeln!(io::stdout(), "ready")?;
    io::stdout().flush()?;
    let _ = io::stdin().read(&mut [0u8; 1])?;
    Ok(())
}

fn rollback(prefix: &Path, expected: &str) -> Result<Value> {
    let _lock = activation_lock(prefix)?;
    let (active, previous) = active(prefix)?;
    ensure!(
        active == expected,
        "activation changed before rollback, retry"
    );
    let previous = previous.context("there is no previous release to roll back to")?;
    verify_directory(&installation(prefix, &previous)?, &previous)?;
    project::atomic(prefix.join("active"), format!("{previous}\n{active}\n"))?;
    installed(prefix)
}

fn install(prefix: &Path, release: &str) -> Result<Value> {
    let home = pack::root();
    verify_directory(&home, engine::VERSION)?;
    #[cfg(unix)]
    let mut command = {
        let mut c = Command::new("/bin/sh");
        c.arg(home.join("scripts/install.sh"));
        c
    };
    #[cfg(windows)]
    let mut command = {
        let mut c = Command::new("powershell.exe");
        // Windows refuses every script file by default. This one was verified above.
        c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(home.join("scripts/install.ps1"));
        c
    };
    // The current, locally trusted installer verifies the requested release
    // with its existing key. No network-delivered script executes on update.
    let result = command
        .arg(release)
        .env("PSYCHOENGINE_NO_PATH", "1")
        .env("PSYCHOENGINE_HOME", prefix)
        .stdout(std::process::Stdio::piped())
        .output()?;
    ensure!(
        result.status.success(),
        "installer failed: {}",
        String::from_utf8_lossy(&result.stderr).trim()
    );
    installed(prefix)
}
pub fn run(args: &[String]) -> Result<Option<Value>> {
    let Some(cmd) = args.first().map(String::as_str) else {
        return Ok(None);
    };
    if !matches!(
        cmd,
        "install"
            | "update"
            | "rollback"
            | "versions"
            | "pin"
            | "unpin"
            | "version"
            | "doctor"
            | "skill"
    ) {
        return Ok(None);
    }
    let values = args
        .iter()
        .skip(1)
        .filter(|v| !matches!(v.as_str(), "--pretty" | "--json"))
        .collect::<Vec<_>>();
    ensure!(
        values.len() == usize::from(matches!(cmd, "install" | "pin")),
        "invalid arguments to pe {cmd}"
    );
    let result = match cmd {
        "doctor" => {
            let mut info = doctor()?;
            info["browser"] = engine::browser::manage("status")
                .unwrap_or_else(|e| json!({"available":false,"reason":e.to_string()}));
            info
        }
        "version" => {
            json!({"name":"PsychoEngine","version":engine::VERSION,"engine":engine::VERSION,"dispatcherProtocol":1,
            "api":world::ENGINE_API,"schema":&*engine::registry::DIGEST})
        }
        "skill" => {
            let info = doctor()?;
            ensure!(
                info["skillReady"] == true,
                "the psychoengine skill is missing"
            );
            json!({"name":"psychoengine","path":info["skill"]})
        }
        "install" => install(&managed()?, &version(values[0])?)?,
        "update" => install(&managed()?, "latest")?,
        "versions" => installed(&managed()?)?,
        "rollback" => rollback(&managed()?, engine::VERSION)?,
        "pin" | "unpin" => {
            let prefix = managed()?;
            let project =
                project_root(None)?.context("run this from a game directory with game.json")?;
            let path = project.join(PIN);
            if path.try_exists()? {
                version_pin(&project)?;
            }
            let value = if cmd == "pin" {
                let v = version(values[0])?;
                installation(&prefix, &v)?;
                project::atomic(path, format!("{v}\n"))?;
                Some(v)
            } else {
                if path.try_exists()? {
                    fs::remove_file(path)?;
                }
                None
            };
            json!({"project":project,"pin":value,"active":active(&prefix)?.0})
        }
        _ => bail!("invalid installation operation"),
    };
    Ok(Some(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_versions() {
        for s in [
            "",
            ".",
            "1.2",
            "v1.2.3/",
            "v01.0.0",
            "☃",
            "../../v1.3.0",
            "0.1.0\n1.0.0",
            "0.1.0+sources",
            "v/../0.1.0",
            "0.0.1-3\\foo",
        ] {
            assert!(version(s).is_err(), "{s}");
        }
        assert_eq!(version("v0.1.0-rc.1").unwrap(), "0.1.0-rc.1");
    }
    fn route(words: &[&str]) -> Selection {
        let args = words.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        selectors(&args, |_, file| {
            assert!(matches!(file, "request.json" | "-"));
            Ok(r#"{"session":"s_123","project":"game"}"#.into())
        })
        .unwrap()
    }

    #[test]
    fn all_request_forms_use_the_same_selector() {
        for words in [
            &["session.open", "game", "--session", "s_123"][..],
            &["session.open", "--project=game", "--session=s_123"],
            &["session.open", r#"{"project":"game","session":"s_123"}"#],
            &["mcp", "--args", "request.json"],
            &["mcp", "--args=request.json"],
            &["session.open", "--args", "-"],
            &["session.open", "-"],
        ] {
            let parsed = route(words);
            assert_eq!(parsed.session.as_deref(), Some("s_123"));
            assert_eq!(parsed.project.as_deref(), Some("game"));
            assert_eq!(parsed.stdin.is_some(), words.contains(&"-"));
        }
    }

    #[test]
    fn flags_can_precede_positional_project_paths() {
        for op in ["session.open", "export", "cook", "dev.route"] {
            let selected = route(&["--pretty", op, "--key", "request", "my game"]);
            assert_eq!(selected.project.as_deref(), Some("my game"));
        }
    }

    #[test]
    fn ordinary_payloads_do_not_choose_the_engine() {
        for words in [
            &["mcp", "--direct"][..],
            &["script.run", "-", "--input", r#"{"session":"s_unrelated"}"#],
            &[
                "script.submit",
                "-",
                "--input",
                r#"{"project":"unrelated"}"#,
            ],
        ] {
            let args = words.iter().map(|s| s.to_string()).collect::<Vec<_>>();
            let selected = selectors(&args, |_, _| panic!("unexpected input read")).unwrap();
            assert!(
                selected.stdin.is_none()
                    && selected.project.is_none()
                    && selected.session.is_none()
            );
        }
    }

    #[test]
    fn checkout_freshness_detects_newer_sources() {
        let dir = env::temp_dir().join(format!("pe-freshness-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("crates/engine/src")).unwrap();
        fs::create_dir_all(dir.join("crates/player/src")).unwrap();
        let src = dir.join("crates/engine/src/lib.rs");
        let psrc = dir.join("crates/player/src/lib.rs");
        fs::write(&src, "// v1").unwrap();
        fs::write(&psrc, "// p1").unwrap();
        let bin = dir.join("engine");
        let wasm = dir.join("player_bg.wasm");
        // Build artifacts newer than sources -> fresh
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&bin, "bin").unwrap();
        fs::write(&wasm, "wasm").unwrap();
        let fresh = checkout_freshness(&dir, &bin, &wasm);
        assert_eq!(fresh["binaryStale"], false);
        assert_eq!(fresh["playerStale"], false);
        assert!(fresh.get("action").is_none());
        // Modify engine source after build -> binaryStale true, playerStale false
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&src, "// v2").unwrap();
        let stale = checkout_freshness(&dir, &bin, &wasm);
        assert_eq!(stale["binaryStale"], true);
        assert_eq!(stale["playerStale"], false);
        assert_eq!(stale["newestSource"], "crates/engine/src/lib.rs");
        assert!(stale["action"].as_str().unwrap().contains("scripts/build.sh"));
        // The renderer is part of the player.
        fs::create_dir_all(dir.join("crates/render/src")).unwrap();
        fs::write(dir.join("crates/render/src/render.rs"), "// r").unwrap();
        assert_eq!(checkout_freshness(&dir, &bin, &wasm)["playerStale"], true);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn checkout_freshness_detects_stale_plugins_and_official_pin_drift() {
        let dir = env::temp_dir().join(format!(
            "pe-plugin-freshness-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("crates/engine/src")).unwrap();
        fs::create_dir_all(dir.join("crates/player/src")).unwrap();
        fs::create_dir_all(dir.join("plugins/demo/src")).unwrap();
        fs::create_dir_all(dir.join("plugins/demo/lib")).unwrap();
        fs::write(dir.join("crates/engine/src/lib.rs"), "// e").unwrap();
        fs::write(dir.join("crates/player/src/lib.rs"), "// p").unwrap();
        let plugin_src = dir.join("plugins/demo/src/lib.rs");
        let plugin_manifest = dir.join("plugins/demo/plugin.json");
        let plugin_wasm = dir.join("plugins/demo/lib/demo.wasm");
        fs::write(&plugin_src, "// plugin v1").unwrap();
        fs::write(
            &plugin_manifest,
            r#"{"id":"demo","version":"0.1.0","wasm":{"entry":"lib/demo.wasm"}}"#,
        )
        .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(25));
        let bin = dir.join("engine");
        let wasm = dir.join("player_bg.wasm");
        let index = dir.join("index.json");
        fs::write(&bin, "bin").unwrap();
        fs::write(&wasm, "wasm").unwrap();
        fs::write(&plugin_wasm, "\0asm").unwrap();
        fs::write(&index, "{\"packages\":[],\"schema\":1}\n").unwrap();
        let official_sha = file_sha(&index).unwrap();

        // Everything fresh and index matches OFFICIAL -> not stale.
        let fresh = checkout_freshness_with_official(&dir, &bin, &wasm, &official_sha);
        assert_eq!(fresh["pluginsStale"], false);
        assert_eq!(fresh["stalePlugins"], json!([]));
        assert_eq!(fresh["officialPinStale"], false);
        assert!(fresh.get("action").is_none());

        // Edit plugin source after wasm + index -> pluginsStale true with ["demo"].
        std::thread::sleep(std::time::Duration::from_millis(25));
        fs::write(&plugin_src, "// plugin v2").unwrap();
        let stale = checkout_freshness_with_official(&dir, &bin, &wasm, &official_sha);
        assert_eq!(stale["pluginsStale"], true);
        assert_eq!(stale["stalePlugins"], json!(["demo"]));
        assert_eq!(stale["officialPinStale"], false);
        assert!(stale["action"].as_str().unwrap().contains("build.sh --plugins"));

        // Rebuilding plugin wasm + staging target/plugins/index.json clears staleness.
        std::thread::sleep(std::time::Duration::from_millis(25));
        fs::write(&plugin_wasm, "\0asm-v2").unwrap();
        fs::create_dir_all(dir.join("target/plugins")).unwrap();
        fs::write(dir.join("target/plugins/index.json"), "{\"packages\":[],\"schema\":1}\n")
            .unwrap();
        let rebuilt = checkout_freshness_with_official(&dir, &bin, &wasm, &official_sha);
        assert_eq!(rebuilt["pluginsStale"], false);
        assert_eq!(rebuilt["stalePlugins"], json!([]));
        assert!(rebuilt.get("action").is_none());

        // Modifying index.json relative to catalog::OFFICIAL triggers officialPinStale + pluginsStale.
        fs::write(&index, "{\"packages\":[{\"id\":\"demo\"}],\"schema\":1}\n").unwrap();
        let drifted = checkout_freshness_with_official(&dir, &bin, &wasm, &official_sha);
        assert_eq!(drifted["pluginsStale"], true);
        assert_eq!(drifted["officialPinStale"], true);
        assert!(drifted["action"].as_str().unwrap().contains("release.sh plugins"));

        let _ = fs::remove_dir_all(&dir);
    }
}
