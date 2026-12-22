//! Only the operator environment selects the allowlist. The project never
//! supplies a path, command line, environment, lookup key or trust switch.
use super::*;
use std::path::PathBuf;
#[cfg(unix)]
use std::{fs, io::Read, path::Path};
const POLICY_BYTES: usize = 256 * 1024;
pub const BINARY_BYTES: usize = 64 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    version: u32,
    allow: Vec<Approval>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Approval {
    actor: String,
    project: PathBuf,
    id: String,
    version: String,
    binary_sha256: String,
    manifest_sha256: String,
    executable: PathBuf,
    grants: Set<String>,
}

pub struct Executable(pub(super) Vec<u8>);

#[cfg(unix)]
fn private_file(path: &Path, root: &Path, limit: usize, binary: bool) -> Result<Vec<u8>> {
    use std::os::unix::fs::MetadataExt;
    ensure!(
        path.is_absolute() && path.canonicalize()? == path && !path.starts_with(root),
        "invalid approval location"
    );
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_file() && metadata.nlink() == 1,
        "expected a regular file"
    );
    let directory = path.parent().context("missing approval parent")?;
    ensure!(
        directory.metadata()?.mode() & 0o022 == 0,
        "operator directory is writable by others"
    );
    let mut file = fs::File::open(path)?;
    let opened = file.metadata()?;
    ensure!(
        opened.dev() == metadata.dev() && opened.ino() == metadata.ino() && opened.nlink() == 1,
        "operator file changed"
    );
    let mode = opened.mode();
    if binary {
        ensure!(
            mode & 0o6022 == 0 && mode & 0o100 != 0,
            "approval needs a plain executable"
        );
    } else {
        ensure!(mode & 0o077 == 0, "policy must be private");
    }
    ensure!(opened.len() <= limit as u64, "operator file exceeds limit");
    let mut bytes = Vec::with_capacity(opened.len() as usize);
    (&mut file).take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= limit && opened.len() == bytes.len() as u64,
        "operator file changed length"
    );
    Ok(bytes)
}

#[cfg(unix)]
fn resolve(policy: &Path, db: &Db, s: &Session, name: &str, pin: &Pin) -> Result<Approval> {
    let bytes = private_file(policy, &db.root, POLICY_BYTES, false)?;
    let policy: Policy = serde_json::from_slice(&bytes)?;
    ensure!(
        policy.version == 1 && policy.allow.len() <= 256,
        "unsupported policy"
    );
    let identity = pin.manifest.identity(name)?;
    let mut approved = policy.allow.into_iter().filter(|v| {
        v.actor == s.actor
            && v.project == db.root
            && v.id == name
            && v.version == pin.manifest.version
            && v.binary_sha256 == pin.manifest.binary_sha256
            && v.manifest_sha256 == identity
    });
    let row = approved.next().context("no matching operator approval")?;
    ensure!(
        approved.next().is_none() && pin.grants.is_subset(&row.grants),
        "approval conflict"
    );
    Ok(row)
}

#[cfg(unix)]
fn binary_format(bytes: &[u8]) -> bool {
    let Some(header) = bytes.get(..4) else {
        return false;
    };
    if cfg!(target_os = "macos") {
        matches!(
            header,
            [0xcf, 0xfa, 0xed, 0xfe]
                | [0xfe, 0xed, 0xfa, 0xcf]
                | [0xca, 0xfe, 0xba, 0xbe]
                | [0xca, 0xfe, 0xba, 0xbf]
        )
    } else {
        header == b"\x7fELF"
    }
}

#[cfg(unix)]
pub fn approve(db: &Db, s: &Session, name: &str, pin: &Pin) -> Result<Executable> {
    s.require("native")?;
    s.require("execute")?;
    let policy = std::env::var_os("ENGINE_NATIVE_POLICY").map(PathBuf::from);
    let permit = policy
        .as_deref()
        .and_then(|path| resolve(path, db, s, name, pin).ok());
    let Some(permit) = permit else {
        return fault(
            "native_policy",
            "An independent operator approval for this actor, project, manifest, binary and grants is required",
            json!({"id":name,"manifestSha256":pin.manifest.identity(name)?}),
        );
    };
    let bytes = private_file(&permit.executable, &db.root, BINARY_BYTES, true);
    if let Ok(bytes) = bytes
        && binary_format(&bytes)
        && crate::pack::sha(&bytes) == pin.manifest.binary_sha256
    {
        return Ok(Executable(bytes));
    }
    fault(
        "native_binary",
        "Approved executable is unavailable or does not match the binary pin",
        json!({"id":name,"binarySha256":pin.manifest.binary_sha256}),
    )
}

#[cfg(not(unix))]
pub fn approve(_db: &Db, _s: &Session, name: &str, _pin: &Pin) -> Result<Executable> {
    fault(
        "native_unavailable",
        "This host has no native guest launcher",
        json!({"id":name}),
    )
}
