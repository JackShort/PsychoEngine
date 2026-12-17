//! Scaffolding and staging an immutable release. Remote publication is a
//! separate maintainer operation. No engine or project command uploads bytes.
use super::*;
use bundle::{Bundle, MAX_ARCHIVE, MAX_INDEX, name, read, sha};
use catalog::Index;

pub fn create(service: &Service, a: &Value) -> Result<Value> {
    let id = name(a.text("id")?)?;
    let path = location(service, a.text("path")?, true)?;
    let version = a.opt("version").unwrap_or("1.0.0");
    let v = semver::Version::parse(version)?;
    ensure!(
        v.build.is_empty() && v.pre.is_empty() && version.len() <= 32,
        "use a stable major.minor.patch version"
    );
    let files = scaffold::source(id, version, a.opt("template").unwrap_or("integer-v1"))?;
    let source = Bundle::load(|key, _| {
        Ok(files
            .get(key)
            .context("missing template source")?
            .as_bytes()
            .to_vec())
    })?;
    let permissions = &source.release.permissions;
    ensure!(!path.exists(), "choose a new package directory");
    fs::create_dir(&path)?;
    for (key, bytes) in files {
        project::atomic(project::local(&path, key)?, bytes)?;
    }
    let release = Bundle::directory(&path)?.release;
    ensure!(
        release == source.release,
        "scaffold changed during creation"
    );
    Ok(
        json!({"id":id,"version":version,"path":path,"release":release,
       "next":{"name":"plugin.package.test","args":{"path":path,"allow":{(id):permissions}}}}),
    )
}
pub fn publish(service: &Service, a: &Value, b: &Bundle, report: Value) -> Result<Value> {
    let folder = location(service, a.text("output")?, true)?;
    if !folder.exists() {
        fs::create_dir(&folder)?
    }
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(project::local(&folder, ".publish.lock")?)?;
    lock.try_lock()
        .context("another release is being staged in this directory")?;
    let index_path = project::local(&folder, "index.json")?;
    let mut index = if index_path.exists() {
        Index::parse(&read(&index_path, MAX_INDEX)?)?
    } else {
        Index::default()
    };
    index.add(&b.release)?;
    let index_bytes = index.bytes()?;
    let path = project::local(&folder, &b.release.archive)?;
    if path.exists() {
        ensure!(
            sha(&read(&path, MAX_ARCHIVE)?) == b.release.sha256,
            "published archive already exists with different bytes"
        );
    } else {
        project::atomic(&path, &b.archive)?;
    }
    ensure!(
        sha(&read(&path, MAX_ARCHIVE)?) == b.release.sha256,
        "written archive failed verification"
    );
    project::atomic(&index_path, &index_bytes)?;
    Ok(
        json!({"release":b.release,"archive":path,"index":index_path,"indexSha256":sha(&index_bytes),
        "verification":report,"destination":"local","uploaded":false}),
    )
}
