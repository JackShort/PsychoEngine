//! The desktop players this installation can pack, one per platform, and the
//! checks each passes before `export.native` puts it beside a game.
//! `scripts/native.sh` builds a player with its notices and a receipt.
use crate::{VERSION, pack};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fmt, fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};

pub mod archive;
pub mod windows;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Macos,
    Windows,
    Linux,
}
/// A platform a game can be exported for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub os: Os,
    pub arm: bool,
}
impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let os = match self.os {
            Os::Macos => "macos",
            Os::Windows => "windows",
            Os::Linux => "linux",
        };
        write!(f, "{os}-{}", if self.arm { "arm64" } else { "x64" })
    }
}
const NAMES: &str = "macos-arm64, macos-x64, windows-x64, windows-arm64, linux-x64 or linux-arm64";
impl Target {
    pub fn host() -> Self {
        Self {
            os: if cfg!(windows) {
                Os::Windows
            } else if cfg!(target_os = "macos") {
                Os::Macos
            } else {
                Os::Linux
            },
            arm: cfg!(target_arch = "aarch64"),
        }
    }
    /// `None` for `native`, which is this machine or whatever
    /// `ENGINE_NATIVE_PLAYER` runs on. `macos-aarch64` and `windows-x86_64`
    /// are accepted too.
    pub fn parse(text: Option<&str>) -> Result<Option<Self>> {
        let Some(text) = text.filter(|t| *t != "native") else {
            return Ok(None);
        };
        let target = text.split_once('-').and_then(|(os, arch)| {
            Some(Self {
                os: match os {
                    "macos" => Os::Macos,
                    "windows" => Os::Windows,
                    "linux" => Os::Linux,
                    _ => return None,
                },
                arm: match arch {
                    "arm64" | "aarch64" => true,
                    "x64" | "x86_64" => false,
                    _ => return None,
                },
            })
        });
        Ok(Some(target.with_context(|| format!("no desktop target {text:?}. Use native, {NAMES}"))?))
    }
    fn player(self) -> &'static str {
        if self.os == Os::Windows { "psychoengine-player.exe" } else { "psychoengine-player" }
    }
    fn folder(self, root: &Path) -> PathBuf {
        let native = root.join("target/native");
        if self == Self::host() { native } else { native.join(self.to_string()) }
    }
    /// How to get a missing or refused player, as one command where there is one.
    fn build(self, root: &Path) -> String {
        let host = Self::host();
        let here = self == host || host.os == Os::Macos && self.os == Os::Windows && !self.arm;
        let folder = self.folder(root);
        let flag = if self == host { String::new() } else { format!(" --target {self}") };
        if !here {
            return format!("Build it with ./scripts/native.sh on a {self} machine at PsychoEngine {VERSION}, then copy its target/native folder to {}", folder.display());
        }
        if !root.join("scripts/native.sh").is_file() {
            let script = if host.os == Os::Windows { "python -X utf8 -B scripts/native_player.py" } else { "./scripts/native.sh" };
            return format!("This installation has no player source. Run {script}{flag} in a PsychoEngine {VERSION} checkout, then copy that player's folder to {}", folder.display());
        }
        if host.os == Os::Windows {
            // Neither cmd nor PowerShell finds a POSIX shell, and all of them find Python.
            return format!("Build it with: python -X utf8 -B \"{}\"", root.join("scripts/native_player.py").display().to_string().replace('\\', "/"));
        }
        format!("Build it with: (cd '{}' && ./scripts/native.sh{flag})", root.display())
    }
    /// The program's file name for a project.
    pub fn executable(self, id: &str) -> String {
        match self.os {
            // Windows opens the device for con.exe, whatever the folder.
            Os::Windows if windows::reserved(id) => {
                let (base, rest) = id.split_at(id.find('.').unwrap_or(id.len()));
                format!("{base}-game{rest}.exe")
            }
            Os::Windows => format!("{id}.exe"),
            _ => id.to_string(),
        }
    }
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(at..at.checked_add(2)?)?.try_into().ok()?))
}
fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?))
}
/// The platform a file runs on, from its own header and never from its name.
/// The flag is true for a library.
fn identify(data: &[u8]) -> Option<(Target, bool)> {
    let on = |os, arm, library| Some((Target { os, arm }, library));
    if u32_at(data, 0)? == 0xfeed_facf {
        let kind = u32_at(data, 12)?;
        return match u32_at(data, 4)? {
            _ if kind != 2 && kind != 6 => None,
            0x0100_000c => on(Os::Macos, true, kind == 6),
            0x0100_0007 => on(Os::Macos, false, kind == 6),
            _ => None,
        };
    }
    if data.starts_with(b"\x7fELF\x02\x01") {
        // A static or position-independent program is type 2 or 3.
        return match (u16_at(data, 16)?, u16_at(data, 18)?) {
            (2 | 3, 62) => on(Os::Linux, false, false),
            (2 | 3, 183) => on(Os::Linux, true, false),
            _ => None,
        };
    }
    if data.starts_with(b"MZ") {
        let at = u32_at(data, 60)? as usize;
        let flags = u16_at(data, at.checked_add(22)?)?;
        if data.get(at..at + 4)? != b"PE\0\0" || u16_at(data, at + 24)? != 0x20b || flags & 2 == 0 {
            return None;
        }
        return match u16_at(data, at + 4)? {
            0x8664 => on(Os::Windows, false, flags & 0x2000 != 0),
            0xaa64 => on(Os::Windows, true, flags & 0x2000 != 0),
            _ => None,
        };
    }
    None
}

/// A player that passed every check, held in memory so the file that was
/// checked is the file that ships.
#[derive(Debug)]
pub struct Player {
    pub target: Target,
    pub bytes: Vec<u8>,
    pub notices: Vec<u8>,
    /// Files that go beside the program: the Direct3D 12 shader compiler.
    pub extras: Vec<(String, Vec<u8>)>,
    pub warnings: Vec<String>,
}

/// The player for one platform. `ENGINE_NATIVE_PLAYER` names a file to use
/// when it runs on the requested platform, or on any when none is requested.
pub fn find(target: Option<Target>) -> Result<Player> {
    find_in(&pack::root(), named(), target)
}
fn named() -> Option<PathBuf> {
    std::env::var_os("ENGINE_NATIVE_PLAYER").filter(|v| !v.is_empty()).map(PathBuf::from)
}
fn player_bin_override() -> Option<PathBuf> {
    std::env::var_os("PSYCHOENGINE_PLAYER_BIN").filter(|v| !v.is_empty()).map(PathBuf::from)
}
/// Part of the path tracer's own shader, which only an authoring player holds.
const TRACER: &[u8] = b"fn path_trace(";
/// Begins a line in the code or the shaders of every tool that is for
/// authoring only, with the tool's name after it: `// pe-authoring-only: NAME`.
const MARK: &[u8] = b"pe-authoring-only: ";
/// Why a compiled player, for the web or the desktop, can't run the scripts that this engine
/// compiles. The player's name goes before it, and after it how to build both.
pub(crate) fn misfit(player: &[u8]) -> Option<&'static str> {
    if after(player, world::SCRIPT_MARK.as_bytes()).next().is_some() {
        None
    } else if after(player, b"pe-script-modules:").next().is_some() {
        Some("and this engine were built from different versions, so the player can't run the scripts of a game")
    } else {
        Some("is from before players named the scripts that they run, so nothing says whether it can run a game")
    }
}
/// What a compiled player holds that is for authoring.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Authoring {
    /// The path tracer.
    pub tracer: bool,
    /// Tools that `--tool` starts, by name.
    pub tools: Vec<String>,
}
impl Authoring {
    /// Look through a player for the web or the desktop. No game ships with
    /// one that holds any of this.
    pub fn of(program: &[u8]) -> Self {
        let mut tools: Vec<String> = after(program, MARK)
            .map(|rest| rest.iter().take(64).take_while(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || **b == b'-').map(|b| char::from(*b)).collect())
            .filter(|name: &String| !name.is_empty())
            .collect();
        tools.sort();
        tools.dedup();
        Self { tracer: after(program, TRACER).next().is_some(), tools }
    }
    pub fn is_empty(&self) -> bool {
        !self.tracer && self.tools.is_empty()
    }
}
impl fmt::Display for Authoring {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let tracer = self.tracer.then(|| "the path tracer".to_string());
        let all: Vec<String> = tracer.into_iter().chain(self.tools.iter().map(|t| format!("the authoring tool {t}"))).collect();
        f.write_str(&all.join(" and "))
    }
}
/// What follows each place where `text` occurs.
fn after<'a>(program: &'a [u8], text: &'static [u8]) -> impl Iterator<Item = &'a [u8]> {
    let mut rest = program;
    std::iter::from_fn(move || {
        // Most places are ruled out by one byte, in a file of some 70 MB.
        while let Some(at) = rest.iter().position(|&b| b == text[0]) {
            rest = &rest[at..];
            if let Some(found) = rest.strip_prefix(text) {
                rest = found;
                return Some(found);
            }
            rest = &rest[1..];
        }
        None
    })
}
/// The player that draws path-traced pictures and films, and its SHA-256.
pub fn tracer() -> Result<(PathBuf, String)> {
    tracer_in(&pack::root(), local())
}
fn tracer_in(root: &Path, found: Result<PathBuf>) -> Result<(PathBuf, String)> {
    let path = found.context("pathTrace draws with the native player and never in the browser")?;
    let (held, sha, misfit) = held(&path)?;
    ensure!(held.tracer, "pathTrace needs the authoring player, and {} has no path tracer. {}", path.display(), authoring_build(root));
    if let Some(why) = misfit {
        bail!("{} {why}. {OLDER} {}", path.display(), authoring_build(root));
    }
    Ok((path, sha))
}
/// The player that holds an authoring tool, and its SHA-256. It runs the tool
/// in a process of its own with `--tool NAME FOLDER`.
pub fn tool(name: &str) -> Result<(PathBuf, String)> {
    tool_in(&pack::root(), local(), name)
}
fn tool_in(root: &Path, found: Result<PathBuf>, name: &str) -> Result<(PathBuf, String)> {
    let path = found.with_context(|| format!("{name} runs in the native authoring player"))?;
    let (held, sha, _) = held(&path)?;
    ensure!(held.tools.iter().any(|t| t == name), "{name} runs in the authoring player, and {} does not have it. {}", path.display(), authoring_build(root));
    Ok((path, sha))
}
const OLDER: &str = "If the engine is the older one, run ./scripts/build.sh. Otherwise build the player again.";
fn authoring_build(root: &Path) -> String {
    format!("{}. That makes the authoring player beside the one that ships. PSYCHOENGINE_PLAYER_BIN can name another", Target::host().build(root))
}
type Held = (Authoring, String, Option<&'static str>);
/// What a player holds, its SHA-256, and why it can't run scripts of this engine.
fn held(path: &Path) -> Result<Held> {
    let read = || format!("cannot read the native player {}", path.display());
    // Reading the file takes a moment, and a model's pictures ask often.
    static LAST: Mutex<Option<((PathBuf, SystemTime, u64), Held)>> = Mutex::new(None);
    let info = fs::metadata(path).with_context(read)?;
    let key = (path.to_owned(), info.modified().with_context(read)?, info.len());
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    Ok(match last.as_ref().filter(|(k, _)| *k == key) {
        Some((_, known)) => known.clone(),
        None => {
            let bytes = fs::read(path).with_context(read)?;
            let known = (Authoring::of(&bytes), pack::sha(&bytes), misfit(&bytes));
            *last = Some((key, known.clone()));
            known
        }
    })
}
/// The player this machine can start, for a route or preview worker in its own process.
/// The authoring player comes first. It draws everything that the shipped one does.
pub fn local() -> Result<PathBuf> {
    let exe = std::env::current_exe().ok();
    local_in(
        &pack::root(),
        exe.as_deref(),
        player_bin_override(),
        named(),
    )
}
pub(crate) fn local_in(
    root: &Path,
    exe: Option<&Path>,
    player_bin: Option<PathBuf>,
    native_player: Option<PathBuf>,
) -> Result<PathBuf> {
    if let Some(path) = player_bin.filter(|p| p.is_file()) {
        return Ok(path);
    }
    let host = Target::host();
    let bin = host.player();
    let authoring = host.folder(root).join("authoring").join(bin);
    if authoring.is_file() {
        return Ok(authoring);
    }
    if let Some(path) = native_player {
        return Ok(path);
    }
    let mut candidates = vec![host.folder(root).join(bin)];
    if let Some(dir) = exe.and_then(Path::parent) {
        candidates.push(dir.join(bin));
    }
    candidates.push(root.join("target/release").join(bin));
    candidates.push(root.join("target/debug").join(bin));
    for path in candidates {
        if path.is_file() {
            return Ok(path);
        }
    }
    bail!("missing native player. {}", host.build(root))
}
fn find_in(root: &Path, named: Option<PathBuf>, wanted: Option<Target>) -> Result<Player> {
    let mut other = String::new();
    if let Some(path) = named {
        let bytes = fs::read(&path).with_context(|| format!("cannot read the player in ENGINE_NATIVE_PLAYER, {}", path.display()))?;
        let (target, _) = identify(&bytes).with_context(|| format!("ENGINE_NATIVE_PLAYER is not a desktop program: {}", path.display()))?;
        if wanted.is_none_or(|w| w == target) {
            return open(root, &path, bytes, target);
        }
        other = format!(" ENGINE_NATIVE_PLAYER is a {target} program.");
    }
    let target = wanted.unwrap_or_else(Target::host);
    let path = target.folder(root).join(target.player());
    ensure!(path.is_file(), "no {target} player at {}.{other} {}", path.display(), target.build(root));
    let bytes = fs::read(&path).with_context(|| format!("cannot read {}", path.display()))?;
    open(root, &path, bytes, target)
}
fn open(root: &Path, path: &Path, bytes: Vec<u8>, target: Target) -> Result<Player> {
    let again = || target.build(root);
    let shown = path.display();
    match identify(&bytes) {
        Some((found, false)) if found == target => {}
        Some((found, false)) => bail!("{shown} is a {found} program, not {target}. {}", again()),
        _ => bail!("{shown} is not a {target} program. {}", again()),
    }
    let held = Authoring::of(&bytes);
    ensure!(held.is_empty(), "{shown} is an authoring player. It holds {held}, which no game ships with. {}", again());
    let file = path.with_file_name("psychoengine-player.json");
    let receipt: Value = fs::read(&file)
        .ok()
        .and_then(|data| serde_json::from_slice(&data).ok())
        .with_context(|| format!("{shown} has no build receipt, so its version is unknown. {}", again()))?;
    let field = |key: &str| receipt[key].as_str().unwrap_or("unknown").to_string();
    ensure!(receipt["schema"] == 1 && field("target") == target.to_string(), "the receipt {} is not for a {target} player. {}", file.display(), again());
    ensure!(field("version") == VERSION, "{shown} is from PsychoEngine {}, and this is {VERSION}. {}", field("version"), again());
    ensure!(field("sha256") == pack::sha(&bytes), "{shown} differs from its build receipt. {}", again());
    let notices = fs::read(path.with_file_name(pack::NATIVE_NOTICES)).with_context(|| format!("missing {} beside {shown}. {}", pack::NATIVE_NOTICES, again()))?;
    ensure!(field("noticesSha256") == pack::sha(&notices), "{} beside {shown} belongs to another build. {}", pack::NATIVE_NOTICES, again());
    if let Some(why) = misfit(&bytes) {
        bail!("{shown} {why}. {OLDER} {}", again());
    }
    let mut warnings = vec![];
    if source_digest(root)?.is_some_and(|now| now != field("sourceSha256")) {
        warnings.push(format!("the {target} player was built before the player's source last changed. {}", again()));
    }
    let mut extras = vec![];
    if target.os == Os::Windows {
        ensure!(windows::subsystem(&bytes) == Some(windows::WINDOWED), "{shown} would open a console window beside the game. {}", again());
        extras = shader_compiler(path.parent().context("missing player folder")?, target)?;
        if !extras.iter().any(|(name, _)| name == "dxcompiler.dll") {
            warnings.push("dxcompiler.dll is not beside the player, so a 3D game needs a Vulkan driver, which current NVIDIA, AMD and Intel drivers include. See Direct3D 12 in docs/native-player.md".into());
        } else if !extras.iter().all(|(_, data)| may_distribute(&pack::sha(data))) {
            warnings.push(NOT_CLEARED.into());
        }
    }
    Ok(Player { target, bytes, notices, extras, warnings })
}
/// Microsoft's shader compiler, as it lies beside the player.
const SHADER_COMPILER: [&str; 2] = ["dxcompiler.dll", "dxil.dll"];
const NOT_CLEARED: &str = "the copy of dxcompiler.dll in this export is not cleared for giving to others. Before you ship the game, take the file from a DXC release and review its terms. See docs/native-player.md";
/// The shader compiler, which Direct3D 12 needs.
/// `scripts/shader_compiler.py` puts it there and its terms in the notices.
fn shader_compiler(folder: &Path, target: Target) -> Result<Vec<(String, Vec<u8>)>> {
    let mut out = vec![];
    for name in SHADER_COMPILER {
        let path = folder.join(name);
        if !path.is_file() {
            continue;
        }
        let data = fs::read(&path)?;
        ensure!(identify(&data) == Some((target, true)), "{} is not a {target} library. Take it from the matching folder of a DXC release", path.display());
        out.push((name.to_string(), data));
    }
    Ok(out)
}
/// Whether Microsoft lets a game include this copy, from the reviewed list.
fn may_distribute(sha256: &str) -> bool {
    let known: Value = serde_json::from_str(include_str!("../../../licenses/shader-compiler.json")).unwrap_or_default();
    known["files"].as_array().is_some_and(|f| f.iter().any(|f| f["sha256"] == sha256 && f["distribute"] == true))
}
/// Why a preview may have failed in this player, if it is one that `scripts/native.sh` built
/// and its source has changed since. It cannot run what a newer engine cooks.
pub(crate) fn outdated(player: &Path) -> Option<String> {
    outdated_in(&pack::root(), player)
}
/// How to build this machine's player anew.
pub(crate) fn rebuild() -> String {
    Target::host().build(&pack::root())
}
fn outdated_in(root: &Path, player: &Path) -> Option<String> {
    let host = Target::host();
    let folder = host.folder(root);
    // The authoring player is built with the one that ships and has no receipt of its own.
    if player.parent().is_none_or(|p| p != folder && p != folder.join("authoring")) {
        return None;
    }
    let now = source_digest(root).ok()??;
    let receipt: Value = serde_json::from_slice(&fs::read(folder.join("psychoengine-player.json")).ok()?).ok()?;
    (receipt["sourceSha256"] != now).then(|| format!("{} was built before the player's source last changed, which may be the reason. {}", player.display(), host.build(root)))
}
/// What the player is compiled from, as `scripts/native_player.py` digests it.
/// `None` in an installation without source.
fn source_digest(root: &Path) -> Result<Option<String>> {
    if !root.join("crates/desktop").is_dir() {
        return Ok(None);
    }
    fn walk(path: &Path, name: String, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
        if path.is_file() {
            out.push((name, path.into()));
            return Ok(());
        }
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let part = entry.file_name().to_string_lossy().into_owned();
            let folder = entry.file_type()?.is_dir();
            if !part.starts_with('.') && !(folder && matches!(part.as_str(), "tests" | "target")) {
                walk(&entry.path(), format!("{name}/{part}"), out)?;
            }
        }
        Ok(())
    }
    let mut files = vec![];
    for name in ["Cargo.lock", "crates/art", "crates/desktop", "crates/interface", "crates/render", "crates/world", "plugins"] {
        if root.join(name).exists() {
            walk(&root.join(name), name.into(), &mut files)?;
        }
    }
    files.sort();
    let mut state = Sha256::new();
    for (name, path) in files {
        state.update(format!("{name}\0{}\n", pack::sha(&fs::read(path)?)));
    }
    Ok(Some(pack::hex(&state.finalize())))
}
/// Add a warning to an export whose program Windows does not start where it lies.
pub fn check_place(export: &mut Value) {
    let length = export["executable"].as_str().unwrap_or_default().encode_utf16().count();
    if length >= 260 && export["target"].as_str().is_some_and(|t| t.starts_with("windows")) {
        let warning = format!("the path of the program has {length} characters, and Windows starts none from 260 on. Move the folder of the game before you start it");
        match export["warnings"].as_array_mut() {
            Some(all) => all.push(json!(warning)),
            None => export["warnings"] = json!([warning]),
        }
    }
}
/// Write the verified program under its game's name.
pub fn write_program(path: &Path, bytes: &[u8]) -> Result<()> {
    fs::write(path, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}
/// Bind a new macOS bundle to its files with a signature that names nobody. The player brings one
/// that covers the bare program, and macOS takes a bundle with only that for a damaged one. Equal
/// bundles get equal signatures. Answers with a warning when this one could not have it.
pub fn seal(app: &Path) -> Option<String> {
    let why = if cfg!(target_os = "macos") {
        let run = std::process::Command::new("/usr/bin/codesign").args(["--force", "--sign", "-"]).arg(app).stdin(std::process::Stdio::null()).output();
        match run {
            Ok(out) if out.status.success() => return None,
            Ok(out) => String::from_utf8_lossy(&out.stderr).trim().to_string(),
            Err(e) => format!("codesign: {e}"),
        }
    } else {
        "only a Mac can do that".into()
    };
    Some(format!("the application bundle is not sealed. macOS can call a downloaded copy damaged until you sign it. Reason: {why}"))
}
/// A Mac or Linux program needs a permission bit that Windows cannot store.
pub fn check_host(target: Target) -> Result<()> {
    ensure!(cfg!(unix) || target.os == Os::Windows, "a {target} export needs file permissions that Windows does not keep. Export it on macOS or Linux");
    Ok(())
}
/// The extra files as the export reports them: SHA-256 by name.
pub fn describe(extras: &[(String, Vec<u8>)]) -> Value {
    extras.iter().map(|(name, data)| (name.clone(), json!(pack::sha(data)))).collect::<serde_json::Map<_, _>>().into()
}

#[cfg(test)]
mod tests;
