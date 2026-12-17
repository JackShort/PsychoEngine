//! Private resources for browser-backed authoring. No runtime assets or
//! credentials are added to a project, an engine install or a web export.
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env,
    path::{Path, PathBuf},
    process::Command,
};
mod archive;
pub(crate) mod ipc;

#[derive(Deserialize)]
struct Lock {
    schema: u32,
    hosts: BTreeMap<String, Host>,
    playwright: Asset,
}
#[derive(Deserialize)]
struct Host {
    node: Asset,
    chromium: Asset,
}
#[derive(Deserialize)]
struct Asset {
    version: String,
    url: String,
    bytes: u64,
    sha256: String,
    entry: String,
    tree: String,
}
#[derive(PartialEq, Eq, Clone, Copy)]
enum Action {
    Status,
    Install,
    Verify,
    Launch,
}

fn flag(name: &str) -> bool {
    env::var(name)
        .is_ok_and(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
}
fn path_var(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}
fn cache() -> Result<PathBuf> {
    let dir = match path_var("PSYCHOENGINE_BROWSER_CACHE") {
        Some(path) => path,
        None => {
            let root = match env::consts::OS {
                "macos" => path_var("HOME").map(|p| p.join("Library/Caches")),
                "windows" => path_var("LOCALAPPDATA"),
                _ => path_var("XDG_CACHE_HOME")
                    .or_else(|| path_var("HOME").map(|p| p.join(".cache"))),
            };
            root.context("Set PSYCHOENGINE_BROWSER_CACHE to an absolute directory")?
                .join("PsychoEngine/browser")
        }
    };
    ensure!(
        dir.is_absolute(),
        "PSYCHOENGINE_BROWSER_CACHE must be an absolute path"
    );
    Ok(dir)
}
fn lock() -> Result<Lock> {
    let lock: Lock = serde_json::from_str(include_str!("browser/lock.json"))?;
    ensure!(lock.schema == 1, "unsupported browser resource lock");
    Ok(lock)
}
fn explicit_node() -> Option<PathBuf> {
    path_var("PSYCHOENGINE_NODE").or_else(|| {
        // The historical SDK environment supplies NODE_LIB and CHROMIUM
        // with a matching node executable on PATH.
        path_var("NODE_LIB")?;
        let exe = if cfg!(windows) { "node.exe" } else { "node" };
        env::split_paths(&env::var_os("PATH")?)
            .filter(|p| p.is_absolute())
            .map(|p| p.join(exe))
            .find(|p| p.is_file())
    })
}
fn explicit_module() -> Option<PathBuf> {
    path_var("PSYCHOENGINE_PLAYWRIGHT").or_else(|| {
        let dir = path_var("NODE_LIB")?;
        let normal = dir.join("playwright/index.mjs");
        Some(if normal.is_file() {
            normal
        } else {
            dir.join("playwright-core/index.mjs")
        })
    })
}
fn usable(file: &Path, executable: bool) -> bool {
    if !file.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if executable {
            return file
                .metadata()
                .is_ok_and(|m| m.permissions().mode() & 0o111 != 0);
        }
    }
    #[cfg(not(unix))]
    let _ = executable;
    true
}
struct Runtime {
    report: Value,
    node: PathBuf,
    module: PathBuf,
    chromium: PathBuf,
}
impl Runtime {
    fn load(action: Action) -> Result<Self> {
        let lock = lock()?;
        let platform = format!("{}-{}", env::consts::OS, env::consts::ARCH);
        let host = lock
            .hosts
            .get(&platform)
            .with_context(|| format!("browser runtime unsupported for {platform}"))?;
        let cache = cache()?;
        let mut report = json!({"host":platform,"cache":cache,"ready":true,"components":{},
            "offline":flag("PSYCHOENGINE_BROWSER_OFFLINE")||flag("PSYCHOENGINE_OFFLINE")||path_var("PSYCHOENGINE_BROWSER_ARCHIVES").is_some(),
            "autoInstall":!env::var("PSYCHOENGINE_BROWSER_AUTO_INSTALL").is_ok_and(|x|matches!(x.to_lowercase().as_str(),"false"|"no"|"off"|"0")),
            "downloadBytes":0});
        let mut select = |kind: &str, item: &Asset, custom: Option<PathBuf>| -> Result<PathBuf> {
            let explicit = custom.is_some();
            let folder =
                cache
                    .join("v1")
                    .join(format!("{kind}-{}-{}", &item.version, &item.sha256[..16]));
            let file = custom.unwrap_or_else(|| folder.join(&item.entry));
            ensure!(
                file.is_absolute(),
                "{kind} override must be an absolute path"
            );
            let executable = kind != "playwright";
            if !explicit && action != Action::Status {
                if !folder.try_exists()? {
                    ensure!(
                        action == Action::Install
                            || (action == Action::Launch && report["autoInstall"] == true),
                        "{kind} not installed. Run browser install or configure explicit paths"
                    );
                    archive::install(item, &folder, kind == "node")
                        .with_context(|| format!("Install {kind} {}", item.version))?;
                } else if action != Action::Launch {
                    archive::verify(item, &folder)?;
                }
            }
            let present = usable(&file, executable);
            if !present {
                if action != Action::Status {
                    bail!(
                        "{kind} is unavailable at {}. Check the explicit path or move the incomplete cache entry aside and run browser install",
                        file.display()
                    )
                }
                report["ready"] = json!(false);
                if !explicit {
                    report["downloadBytes"] =
                        json!(report["downloadBytes"].as_u64().unwrap_or(0) + item.bytes)
                }
            }
            report["components"][kind] = if explicit {
                json!({"source":"explicit","path":file,"ready":present})
            } else {
                json!({"source":"managed","path":file,"ready":present,"version":item.version,"url":item.url,
                    "sha256":item.sha256,"bytes":item.bytes,"tree":item.tree})
            };
            Ok(file)
        };
        let node = select("node", &host.node, explicit_node())?;
        let module = select("playwright", &lock.playwright, explicit_module())?;
        let chromium = select("chromium", &host.chromium, path_var("CHROMIUM"))?;
        Ok(Self {
            report,
            node,
            module,
            chromium,
        })
    }
    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.node);
        cmd.env("PSYCHOENGINE_PLAYWRIGHT", &self.module)
            .env("CHROMIUM", &self.chromium)
            .env_remove("NODE_OPTIONS")
            .env_remove("NODE_PATH");
        cmd
    }
}
/// Status never writes or downloads. Verify checks each installed tree against
/// the embedded lock without needing network access or a running display.
pub fn manage(action: &str) -> Result<Value> {
    let action = match action {
        "status" => Action::Status,
        "install" => Action::Install,
        "verify" => Action::Verify,
        _ => bail!("expected browser status, install or verify"),
    };
    let mut runtime = Runtime::load(action)?;
    if action == Action::Verify {
        let check=runtime.command().arg("--input-type=module").arg("--eval").arg(
            r#"import {pathToFileURL} from 'node:url'
            const {chromium}=await import(pathToFileURL(process.env.PSYCHOENGINE_PLAYWRIGHT))
            if(!chromium?.launch || Number(process.versions.node.split('.')[0])<20)throw Error("Expected Playwright Chromium and Node >=20")
            console.log(process.versions.node)"#).output().context("Start Node for browser verify")?;
        ensure!(
            check.status.success(),
            "Browser dependencies failed to load: {}",
            String::from_utf8_lossy(&check.stderr)
                .chars()
                .take(500)
                .collect::<String>()
        );
        runtime.report["nodeVersion"] = json!(String::from_utf8_lossy(&check.stdout).trim());
        runtime.report["verified"] = json!(true);
        runtime.report["scope"] = json!(
            "Managed files, executable paths and Playwright import. Use view.diagnose or render.capture to test the adapter."
        );
    }
    Ok(runtime.report)
}
pub(crate) fn command() -> Result<Command> {
    Ok(Runtime::load(Action::Launch)?.command())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_lock_is_complete() {
        let lock = lock().unwrap();
        for tag in [
            "macos-aarch64",
            "macos-x86_64",
            "linux-x86_64",
            "windows-x86_64",
        ] {
            let host = &lock.hosts[tag];
            for item in [&host.node, &host.chromium, &lock.playwright] {
                assert!(item.url.starts_with("https://"));
                assert!(item.bytes > 0 && item.bytes < 512 * 1024 * 1024);
                for d in [&item.sha256, &item.tree] {
                    assert!(d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()));
                }
            }
        }
    }
}
