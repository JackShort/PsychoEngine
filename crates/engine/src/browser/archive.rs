//! Only the compiled distribution table supplies inputs. Never invoke a package
//! manager, archive program, installer, or a post-install script.
use super::{Asset, flag};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env,
    fs::{self, File},
    io::{self, BufReader, Read, Write},
    path::{Component, Path, PathBuf},
    time::Duration,
};
type Entries = BTreeMap<String, String>;

fn copy(input: impl Read, mut out: impl Write, size: u64) -> Result<String> {
    let mut hasher = Sha256::new();
    let mut source = input.take(size + 1);
    let mut buf = [0_u8; 64 * 1024];
    let mut count = 0;
    loop {
        let n = source.read(&mut buf)?;
        if n == 0 {
            break;
        }
        count += n as u64;
        out.write_all(&buf[..n])?;
        hasher.update(&buf[..n]);
    }
    ensure!(count == size, "expected {size} bytes, received {count}");
    Ok(crate::pack::hex(&hasher.finalize()))
}

fn obtain(item: &Asset, to: &Path) -> Result<()> {
    let output = File::create_new(to)?;
    let name = item
        .url
        .rsplit('/')
        .next()
        .context("missing archive name")?;
    let digest = if let Some(dir) = env::var_os("PSYCHOENGINE_BROWSER_ARCHIVES") {
        let source = Path::new(&dir).join(name);
        let file = File::open(&source)
            .with_context(|| format!("Missing pinned archive {}", source.display()))?;
        copy(file, output, item.bytes)?
    } else {
        ensure!(
            !flag("PSYCHOENGINE_OFFLINE") && !flag("PSYCHOENGINE_BROWSER_OFFLINE"),
            "browser runtime unavailable offline. Set PSYCHOENGINE_BROWSER_ARCHIVES or run browser install online"
        );
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(3)
            .timeout_connect(Some(Duration::from_secs(25)))
            .timeout_global(Some(Duration::from_secs(600)))
            .build()
            .into();
        let mut response=agent.get(&item.url).call().with_context(||format!(
            "Could not download {}. For offline or managed networks use PSYCHOENGINE_BROWSER_ARCHIVES",item.url))?;
        copy(response.body_mut().as_reader(), output, item.bytes)?
    };
    ensure!(
        digest == item.sha256,
        "SHA-256 mismatch for {name}, refusing to extract"
    );
    Ok(())
}

// Accept only normalized, relative member names. The macOS framework aliases
// are also relative. No file is ever extracted through an archive symlink.
fn safe(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && !name.contains(['\\', ':', '\0'])
            && name.split('/').all(|part| !matches!(part, "" | "." | ".."))
            && Path::new(name)
                .components()
                .all(|p| matches!(p, Component::Normal(_))),
        "unsafe archive member"
    );
    Ok(())
}
fn write_file(
    root: &Path,
    name: &str,
    size: u64,
    exec: bool,
    reader: impl Read,
    entries: &mut Entries,
) -> Result<()> {
    safe(name)?;
    let file = root.join(name);
    fs::create_dir_all(file.parent().context("empty target path")?)?;
    let out = File::create_new(&file)?;
    let digest = copy(reader, &out, size)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        out.set_permissions(fs::Permissions::from_mode(if exec { 0o700 } else { 0o600 }))?;
    }
    #[cfg(not(unix))]
    let _ = exec;
    entries.insert(name.into(), format!("f{digest}"));
    Ok(())
}
fn tree(rows: &Entries) -> String {
    let mut sha = Sha256::new();
    for (name, label) in rows {
        sha.update(name.as_bytes());
        sha.update(b"\0");
        sha.update(label.as_bytes());
        sha.update(b"\n");
    }
    crate::pack::hex(&sha.finalize())
}
fn unpack(item: &Asset, archive: &Path, root: &Path, node: bool) -> Result<()> {
    let input = BufReader::new(File::open(archive)?);
    let mut rows = Entries::new();
    let mut left = 1024_u64 * 1024 * 1024;
    let license = format!("{}/LICENSE", item.entry.split('/').next().unwrap());
    let keep = |s: &str| !node || s == item.entry || s == license;
    let mut charge = |size: u64| -> Result<()> {
        left = left
            .checked_sub(size)
            .context("expanded runtime exceeds 1 GiB")?;
        Ok(())
    };
    if item.url.ends_with(".zip") {
        let mut zip = zip::ZipArchive::new(input)?;
        let mut links = Vec::new();
        for i in 0..zip.len() {
            let entry = zip.by_index(i)?;
            if entry.is_dir() || !keep(entry.name()) {
                continue;
            }
            let name = entry.name().to_owned();
            charge(entry.size())?;
            if entry.is_symlink() {
                safe(&name)?;
                ensure!(entry.size() < 4096, "oversized framework link");
                let target = io::read_to_string(entry)?;
                safe(&target)?;
                rows.insert(
                    name.clone(),
                    format!("l{}", crate::pack::sha(target.as_bytes())),
                );
                links.push((name, target));
            } else {
                let exec = entry.unix_mode().is_some_and(|mode| mode & 0o111 != 0);
                write_file(root, &name, entry.size(), exec, entry, &mut rows)?;
            }
        }
        #[cfg(unix)]
        for (name, target) in links {
            std::os::unix::fs::symlink(target, root.join(name))?;
        }
        #[cfg(not(unix))]
        ensure!(links.is_empty(), "unsupported runtime symlink");
    } else {
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(input));
        for entry in tar.entries()? {
            let entry = entry?;
            if entry.header().entry_type().is_dir() {
                continue;
            }
            let name = std::str::from_utf8(&entry.path_bytes())?.to_owned();
            if !keep(&name) {
                continue;
            }
            ensure!(
                entry.header().entry_type().is_file(),
                "unexpected archive entry"
            );
            charge(entry.size())?;
            let exec = entry.header().mode()? & 0o111 != 0;
            write_file(root, &name, entry.size(), exec, entry, &mut rows)?;
        }
    }
    ensure!(
        tree(&rows) == item.tree,
        "unpacked tree checksum mismatch for {}",
        item.entry
    );
    Ok(())
}
fn inspect(root: &Path, dir: &Path, entries: &mut Entries) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() {
            inspect(root, &path, entries)?;
            continue;
        }
        let name = path
            .strip_prefix(root)?
            .to_str()
            .context("non-UTF-8 browser file")?
            .replace('\\', "/");
        let record = if kind.is_file() {
            let source = File::open(&path)?;
            let size = source.metadata()?.len();
            ensure!(size <= 1024 * 1024 * 1024, "oversized browser file");
            format!("f{}", copy(source, io::sink(), size)?)
        } else if kind.is_symlink() {
            let target = fs::read_link(&path)?;
            format!(
                "l{}",
                crate::pack::sha(target.to_str().context("invalid link")?.as_bytes())
            )
        } else {
            bail!("unexpected browser cache entry {}", path.display())
        };
        entries.insert(name, record);
    }
    Ok(())
}
pub fn verify(item: &Asset, dir: &Path) -> Result<()> {
    ensure!(dir.symlink_metadata()?.is_dir(), "invalid cache path");
    let mut entries = Entries::new();
    inspect(dir, dir, &mut entries)?;
    ensure!(
        tree(&entries) == item.tree,
        "browser cache checksum mismatch at {}. Move this directory aside and run browser install again",
        dir.display()
    );
    Ok(())
}
struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
pub fn install(item: &Asset, dir: &Path, node: bool) -> Result<()> {
    let folder = dir.parent().context("missing browser cache")?;
    fs::create_dir_all(folder)?;
    let lock = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(folder.join("install.lock"))?;
    lock.lock()?;
    if dir.try_exists()? {
        return verify(item, dir);
    }
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let scratch = folder.join(format!(".install-{}-{id}", std::process::id()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&scratch)?;
    }
    #[cfg(not(unix))]
    fs::create_dir(&scratch)?;
    let stage = Stage(scratch);
    let archive = stage.0.join("download");
    let unpacked = stage.0.join("unpacked");
    fs::create_dir(&unpacked)?;
    obtain(item, &archive)?;
    unpack(item, &archive, &unpacked, node)?;
    fs::rename(unpacked, dir)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalize_members() {
        for path in [
            "../bin",
            "/tmp/x",
            "a/./b",
            "a/../b",
            "C:/path",
            "a\\b",
            "con:stream",
            "//host",
            "a//b",
        ] {
            assert!(safe(path).is_err(), "{path}");
        }
        assert!(safe("Versions/Current/Resources").is_ok());
    }
    #[test]
    fn exact_length() {
        for size in [1, 3] {
            assert!(copy(b"ok".as_slice(), io::sink(), size).is_err());
        }
        assert!(copy(b"ok".as_slice(), io::sink(), 2).is_ok());
    }
}
