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
    use qualify::limit;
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
    Ok(())
}
/// A report and its trials, in the order they run, with one median each.
fn timed(key: &str, a: [f64; 2], b: [f64; 2]) -> (Value, Value) {
    let trials = [("a", a[0]), ("b", b[0]), ("b", b[1]), ("a", a[1])];
    let trials = trials.map(|(source, ms)| json!({"source":source,"times":[16.6,16.6,16.6],"gpu":[],key:[ms*3.,ms,ms*0.9]}));
    let change = ((b[0] + b[1]) / (a[0] + a[1]) - 1.) * 100.;
    let gpu = if key == "gpu" { json!(change) } else { Value::Null };
    (json!({"deltaPct":{"gpuMedian":gpu,"intervalMedian":if key == "gpu" { 0. } else { change }}}), json!(trials))
}
#[test]
fn a_time_limit_judges_steady_trials_only() {
    use qualify::{Time, judge};
    let verdict = |(data, trials): &(Value, Value), limit| judge(data, trials, limit);
    for key in ["gpu", "times"] {
        assert_eq!(verdict(&timed(key, [4., 4.1], [3.6, 3.5]), Some(10.)), Time::Within, "faster");
        assert_eq!(verdict(&timed(key, [4., 4.1], [4.2, 4.3]), Some(10.)), Time::Within, "a little slower");
        assert_eq!(verdict(&timed(key, [4., 4.1], [6., 6.2]), Some(10.)), Time::Over, "slower");
    }
    // Measured on a graphics card that changed its clock. Either side can be the noisy one,
    // and a change that looks faster is as little worth.
    for (a, b) in [([1.88, 8.05], [1.97, 8.15]), ([4., 4.1], [1.97, 8.15]), ([1.88, 8.05], [1.8, 1.8])] {
        let noisy = timed("gpu", a, b);
        let Time::Undecided(reason) = verdict(&noisy, Some(50.)) else { panic!("{a:?} against {b:?} was judged") };
        let side = if a == [4., 4.1] { ["candidate", "1.97", "8.15"] } else { ["reference", "1.88", "8.05"] };
        assert!(side.iter().all(|word| reason.contains(word)) && reason.contains("limit of 50%"), "{reason}");
        assert_eq!(verdict(&noisy, None), Time::Within, "nobody asked");
    }
}
#[test]
fn a_time_limit_is_undecided_without_two_trials_of_each_revision() {
    use qualify::{Time, judge};
    let undecided = |data: &Value, trials: &Value| match judge(data, trials, Some(10.)) {
        Time::Undecided(reason) => reason,
        judged => panic!("{judged:?} from {trials}"),
    };
    let (data, trials) = timed("gpu", [4., 4.], [4., 4.]);
    assert!(undecided(&data, &json!(&trials.as_array().unwrap()[..3])).contains("reference needs two trials and has 1"));
    assert!(undecided(&data, &json!(&trials.as_array().unwrap()[1..3])).contains("reference needs two trials and has 0"));
    let mut empty = trials.clone();
    empty[2]["gpu"] = json!([]);
    assert!(undecided(&data, &empty).contains("candidate needs two trials and has 1"));
    assert!(undecided(&json!({}), &trials).contains("no time was measured"));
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
/// Cargo refuses a workspace that lacks one of its members.
#[test]
fn a_fork_has_every_crate_of_the_workspace() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let files = source::engine(&root)?;
    let found = |dir: &str| -> Result<Vec<String>> {
        let mut names = vec![];
        for e in fs::read_dir(root.join(dir))? {
            let name = format!("{dir}/{}/Cargo.toml", e?.file_name().to_string_lossy());
            if root.join(&name).is_file() {
                names.push(name);
            }
        }
        Ok(names)
    };
    let manifests = [found("crates")?, found("plugins")?].concat();
    assert!(manifests.len() > 20, "{manifests:?}");
    for name in manifests {
        assert!(files.contains_key(&name), "{name} is missing");
    }
    Ok(())
}
#[test]
fn a_fork_path_leaves_room_for_the_files_of_its_build() {
    let long = |n: usize| PathBuf::from(format!("C:/{}", "ü".repeat(n - 3)));
    assert!(fits_windows(&long(LONGEST)));
    assert!(!fits_windows(&long(LONGEST + 1)));
}
