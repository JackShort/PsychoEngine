use super::*;
struct Folder(PathBuf);
impl Folder {
    fn new(label: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("oe-fork-{label}-{}-{}", std::process::id(), now()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn revision_tracks_names_and_bytes() -> Result<()> {
    let a = Folder::new("hash");
    fs::write(a.0.join("a"), "one")?;
    fs::write(a.0.join("c"), "three")?;
    let original = tree(&a.0)?;
    let holder = Folder::new("copy");
    let b = holder.0.join("tree");
    source::copy(&a.0, &b, &original)?;
    assert_eq!(seal(&tree(&b)?)?, seal(&original)?);
    fs::write(b.join("a"), "changed")?;
    fs::rename(b.join("c"), b.join("b"))?;
    let delta = source::changes(&original, &tree(&b)?);
    assert_eq!(delta.len(), 3);
    assert_eq!(delta[0]["file"], "a");
    assert!(delta[1]["before"].is_null());
    assert!(delta[2]["after"].is_null());
    assert_ne!(seal(&tree(&b)?)?, seal(&original)?);
    assert!(token(&seal(&original)?).is_ok());
    assert!(token("deadbeef").is_err());
    assert!(token(&"z".repeat(64)).is_err());
    Ok(())
}
#[cfg(unix)]
#[test]
fn no_linked_sources_or_outputs() -> Result<()> {
    let a = Folder::new("linked");
    let b = Folder::new("external");
    fs::write(b.0.join("code.rs"), "outside")?;
    std::os::unix::fs::symlink(&b.0, a.0.join("src"))?;
    assert!(tree(&a.0).is_err());
    for s in ["src/new.rs", "../code.rs", "/tmp/new.rs"] {
        assert!(path(&a.0, s).is_err());
    }
    Ok(())
}
#[test]
fn explicit_regression_limit_fails_closed() -> Result<()> {
    use qualify::{limit, permitted};
    for v in [
        json!("NaN"),
        json!("inf"),
        json!(-0.01),
        json!(false),
        json!({}),
        Value::Null,
    ] {
        assert!(limit(&json!({"maxRegression":v})).is_err());
    }
    let cap = limit(&json!({"maxRegression":"3.2"}))?;
    assert_eq!(cap, limit(&json!({"maxRegression":3.2}))?);
    assert!(!permitted(&json!({}), cap));
    assert!(permitted(&json!({}), limit(&json!({}))?));
    assert!(!permitted(
        &json!({"deltaPct":{"gpuMedian":3.21,"intervalMedian":-1}}),
        cap
    ));
    assert!(permitted(
        &json!({"deltaPct":{"gpuMedian":3.20,"intervalMedian":10}}),
        cap
    ));
    assert!(permitted(
        &json!({"deltaPct":{"gpuMedian":null,"intervalMedian":-3}}),
        cap
    ));
    Ok(())
}
#[test]
fn evidence_bound_to_comparison() -> Result<()> {
    let dir = Folder::new("art");
    let mut r = json!({"order":"ABBA","details":sha(b"data"),"images":vec![sha(b"frame");4]});
    fs::write(dir.0.join("trials.json"), "data")?;
    for i in 0..4 {
        fs::write(dir.0.join(format!("frame-{i}.png")), "frame")?;
    }
    qualify::artifacts(&dir.0, &r)?;
    fs::write(dir.0.join("frame-3.png"), "wrong")?;
    assert!(qualify::artifacts(&dir.0, &r).is_err());
    r["images"][3] = json!(sha(b"wrong"));
    qualify::artifacts(&dir.0, &r)?;
    fs::write(dir.0.join("trials.json"), "edited")?;
    assert!(qualify::artifacts(&dir.0, &r).is_err());
    Ok(())
}
#[test]
fn cache_may_be_absent_but_must_remain_a_local_directory() -> Result<()> {
    let holder = Folder::new("cache-state");
    check_cache(&holder.0)?;
    let cache = holder.0.join("cache");
    fs::create_dir(&cache)?;
    check_cache(&holder.0)?;
    fs::remove_dir(&cache)?;
    fs::write(&cache, b"file")?;
    assert!(check_cache(&holder.0).is_err());
    #[cfg(unix)]
    {
        fs::remove_file(&cache)?;
        let other = Folder::new("cache-other");
        std::os::unix::fs::symlink(&other.0, &cache)?;
        assert!(check_cache(&holder.0).is_err());
    }
    Ok(())
}
