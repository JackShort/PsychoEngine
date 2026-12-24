use super::*;
use std::collections::BTreeSet;
pub(super) type Files = Map<String, String>;
pub(super) fn sha(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}
pub(super) fn sha_file(path: &Path) -> Result<String> {
    ensure!(
        fs::symlink_metadata(path)?.is_file(),
        "regular file required {}",
        path.display()
    );
    let mut h = Sha256::new();
    std::io::copy(&mut fs::File::open(path)?, &mut h)?;
    Ok(format!("{:x}", h.finalize()))
}
fn walk(root: &Path, part: &str, out: &mut Files, source: bool) -> Result<()> {
    let target = if part.is_empty() {
        root.to_path_buf()
    } else {
        path(root, part)?
    };
    let kind = fs::symlink_metadata(&target)?.file_type();
    if kind.is_file() {
        out.insert(part.into(), sha_file(&target)?);
        return Ok(());
    }
    ensure!(
        kind.is_dir(),
        "unexpected link or device {}",
        target.display()
    );
    for e in fs::read_dir(target)? {
        let file = e?
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("expected UTF-8 file name"))?;
        if source
            && (file.starts_with('.')
                || matches!(
                    file.as_str(),
                    "__pycache__" | "target" | "node_modules" | "dist"
                )
                || (part == "tests" && file != "fixtures" && root.join(part).join(&file).is_dir())
                || file.ends_with(".pyc"))
        {
            continue;
        }
        let name = if part.is_empty() {
            file
        } else {
            format!("{part}/{file}")
        };
        walk(root, &name, out, source)?;
    }
    Ok(())
}
pub(super) fn tree(root: &Path) -> Result<Files> {
    let mut files = Files::new();
    walk(root, "", &mut files, false)?;
    Ok(files)
}
/// The folders of the plugins that the workspace builds. Others may lie beside them.
fn plugins(manifest: &str) -> impl Iterator<Item = &str> {
    manifest
        .lines()
        .skip_while(|l| !l.starts_with("members"))
        .take_while(|l| !l.starts_with(']'))
        .filter_map(|l| l.trim().strip_prefix('"')?.split_once('"').map(|(p, _)| p))
        .filter(|p| p.starts_with("plugins/"))
}
pub(super) fn engine(root: &Path) -> Result<Files> {
    // Never descend into user projects, imported assets, local credentials,
    // exports, actor caches, private recordings or the current target tree.
    let mut files = Files::new();
    for part in [
        "Cargo.toml",
        "Cargo.lock",
        "LICENSE",
        "crates",
        "assets/favicons/icon-512.png",
        "scripts",
        "tools/forks",
        "tools/live",
        "tools/preview.mjs",
        "web",
        "tests",
        "kits",
        "licenses",
        "engine",
        "pe",
        "package.json",
        "README.md",
        "examples/programs",
    ] {
        walk(root, part, &mut files, true)?;
    }
    for part in plugins(&fs::read_to_string(path(root, "Cargo.toml")?)?) {
        walk(root, part, &mut files, true)?;
    }
    for file in fs::read_dir(path(root, "docs")?)? {
        let file = file?;
        if file.path().extension().is_some_and(|v| v == "md") {
            walk(
                root,
                &format!("docs/{}", file.file_name().to_string_lossy()),
                &mut files,
                true,
            )?;
        }
    }
    Ok(files)
}
pub(super) fn game(root: &Path, game: &world::Project) -> Result<Files> {
    let mut files = Files::new();
    for name in ::engine::source::inspect(root)?
        .into_keys()
        .chain(game.assets.values().map(|a| a.source.clone()))
    {
        let file = path(root, &name)?;
        files.insert(name, sha_file(&file)?);
    }
    Ok(files)
}
pub(super) fn copy(root: &Path, destination: &Path, files: &Files) -> Result<()> {
    fs::create_dir(destination)?;
    for (name, expected) in files {
        let src = path(root, name)?;
        let dest = path(destination, name)?;
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::copy(&src, &dest).with_context(|| format!("copy {name}"))?;
        ensure!(
            &sha_file(&dest)? == expected,
            "file changed while taking snapshot {name}"
        );
    }
    Ok(())
}
pub(super) fn changes(a: &Files, b: &Files) -> Vec<Value> {
    a.keys()
        .chain(b.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|k| a.get(*k) != b.get(*k))
        .map(|k| json!({"file":k,"before":a.get(k),"after":b.get(k)}))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fork_holds_every_file_the_engine_compiles_in() -> Result<()> {
        let root = ::engine::project::canonical(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))?;
        let files = engine(&root)?;
        let mut included = 0;
        for name in files.keys().filter(|n| (n.starts_with("crates/") || n.starts_with("plugins/")) && n.ends_with(".rs")) {
            let text = fs::read_to_string(path(&root, name)?)?;
            for call in ["include_str!(\"", "include_bytes!(\""] {
                for file in text.split(call).skip(1).filter_map(|rest| rest.split('"').next()) {
                    let mut at: Vec<&str> = name.split('/').collect();
                    at.pop();
                    for part in file.split('/') {
                        if part == ".." { at.pop(); } else { at.push(part); }
                    }
                    let file = at.join("/");
                    // Strings that only mention a file are not compiled in.
                    if root.join(&file).is_file() {
                        ensure!(files.contains_key(&file), "{name} compiles in {file}, which a fork leaves out");
                        included += 1;
                    }
                }
            }
        }
        ensure!(included > 50, "found only {included} included files");
        Ok(())
    }
}
