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

fn argument(args: &[String], name: &str) -> Option<String> {
    for (i, s) in args.iter().enumerate() {
        if let Some(v) = s.strip_prefix("--").and_then(|x| x.strip_prefix(name)) {
            if v.is_empty() {
                return args.get(i + 1).cloned();
            }
            if let Some(value) = v.strip_prefix('=') {
                return Some(value.to_owned());
            }
        }
        if s.starts_with('{')
            && let Ok(v) = serde_json::from_str::<Value>(s)
            && let Some(value) = v.get(name).and_then(Value::as_str)
        {
            return Some(value.to_owned());
        }
    }
    None
}

fn project_root(args: &[String]) -> Result<Option<PathBuf>> {
    let explicit = argument(args, "project").or_else(|| {
        matches!(
            args.first().map(String::as_str),
            Some("export" | "cook" | "dev.route" | "session.open")
        )
        .then(|| args.get(1).filter(|s| !s.starts_with(['-', '{'])).cloned())
        .flatten()
    });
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

fn select(args: &[String], state: &Path, current: String) -> Result<String> {
    if matches!(
        args.first().map(String::as_str),
        Some("install" | "rollback" | "update" | "pin" | "unpin" | "versions")
    ) {
        return Ok(current);
    }
    // A reconnect belongs to the process that originally opened the session.
    if let Some(sid) = argument(args, "session")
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
    if let Some(dir) = project_root(args)? {
        let path = dir.join(PIN);
        if path.try_exists()? {
            return version(read_small(&path)?.trim());
        }
    }
    Ok(current)
}

/// Only the one installed dispatcher reads active. A versioned process or
/// child worker never switches versions halfway through an operation.
pub fn launch(args: &[String]) -> Result<()> {
    let exe = env::current_exe()?;
    if !exe.file_name().is_some_and(|v| v == NAME) {
        return Ok(());
    }
    let Some(bin) = exe.parent().filter(|p| p.ends_with("bin")) else {
        return Ok(());
    };
    let prefix = bin.parent().context("missing installation root")?;
    if prefix.join(RELEASE).is_file() || prefix.join("sdk.json").is_file() {
        return Ok(());
    }
    let (current, _) = active(prefix)?;
    let state = env::var_os("ENGINE_STATE")
        .map(PathBuf::from)
        .unwrap_or_else(|| prefix.join("state"));
    let selected = select(args, &state, current)?;
    let home = installation(prefix, &selected)?;
    let mut cmd = Command::new(home.join("bin").join(NAME));
    cmd.args(args)
        .env("ENGINE_HOME", &home)
        .env("ENGINE_STATE", state)
        .env("PSYCHOENGINE_HOME", prefix)
        .env("PSYCHOENGINE_SELECTED", &selected);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(cmd.exec().into())
    }
    #[cfg(not(unix))]
    std::process::exit(cmd.status()?.code().unwrap_or(1))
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
    let version = env!("CARGO_PKG_VERSION");
    let inventory = if packaged {
        verify_directory(&home, version)?
    } else {
        Value::Null
    };
    let player = home.join("target/client/player_bg.wasm");
    let web = home.join("web/runtime.mjs");
    let player_ready =
        player.is_file() && web.is_file() && home.join("target/client/player.js").is_file();
    let mut result = json!({"name":"PsychoEngine","version":version,"api":world::ENGINE_API,
        "schema":&*engine::registry::DIGEST,"mode":if packaged{"distribution"}else if home.join("sdk.json").is_file(){"sdk"}else{"checkout"},
        "home":home,"state":engine::service::Service::local().state,
        "inventory":inventory,"player":{"ready":player_ready,"wasm":player},
        "skill":skill.parent(),"skillReady":skill.is_file(),"mcp":{"name":"psychoengine","command":"pe","args":["mcp"]},
        "ready":player_ready && skill.is_file()});
    if let Some(dir) = project_root(&[])?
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
    }
    Ok(result)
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
        pack::root().canonicalize()? == active.canonicalize()?,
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

fn rollback(prefix: &Path) -> Result<Value> {
    let lock = prefix.join(".activation");
    fs::create_dir(&lock).context("an installation or rollback is in progress")?;
    let outcome = (|| {
        let (active, previous) = active(prefix)?;
        let previous = previous.context("there is no previous release to roll back to")?;
        verify_directory(&installation(prefix, &previous)?, &previous)?;
        project::atomic(prefix.join("active"), format!("{previous}\n{active}\n"))?;
        installed(prefix)
    })();
    fs::remove_dir(&lock)?;
    outcome
}

fn install(prefix: &Path, release: &str) -> Result<Value> {
    let home = pack::root();
    verify_directory(&home, env!("CARGO_PKG_VERSION"))?;
    #[cfg(unix)]
    let mut command = {
        let mut c = Command::new("/bin/sh");
        c.arg(home.join("scripts/install.sh"));
        c
    };
    #[cfg(windows)]
    let mut command = {
        let mut c = Command::new("powershell.exe");
        c.args(["-NoProfile", "-NonInteractive", "-File"])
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
            json!({"name":"PsychoEngine","version":env!("CARGO_PKG_VERSION"),"engine":env!("CARGO_PKG_VERSION"),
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
        "rollback" => rollback(&managed()?)?,
        "pin" | "unpin" => {
            let prefix = managed()?;
            let project =
                project_root(args)?.context("run this from a game directory with game.json")?;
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
    #[test]
    fn recognizes_explicit_session_forms() {
        for row in [
            vec!["--session", "s_123"],
            vec!["runtime.query", "--session=s_123"],
            vec!["session.attach", r#"{"session":"s_123"}"#],
        ] {
            let args = row.into_iter().map(str::to_owned).collect::<Vec<_>>();
            assert_eq!(argument(&args, "session").as_deref(), Some("s_123"));
        }
    }
}
