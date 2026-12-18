use super::*;
use bundle::{Bundle, Release};
use resolve::{Pool, Request};

fn fixture() -> Map<String, Vec<u8>> {
    let limits = json!({"fuel":10000,"memoryPages":0,"hostCalls":1,"outputs":0});
    let m = json!({"schema":1,"id":"length","version":"1.0.0","title":"Length","description":"Count arguments",
        "license":"UNLICENSED","engine":format!("^{}",env!("CARGO_PKG_VERSION")),"targets":["headless","web"],"permissions":[],
        "capabilities":["count"],"resources":limits,"dependencies":{},"docs":"README.md",
        "examples":["example.psy"],"tests":["cases.json"],"files":["src.wat","README.md","example.psy","cases.json"],
        "wasm":{"entry":"src.wat","manifest":{"abi":1,"profile":"integer-v1","version":"1.0.0",
            "targets":["web","headless"],"capabilities":[],"imports":[],"limits":limits}}});
    Map::from([
        ("plugin.json".into(), serde_json::to_vec(&m).unwrap()),
        (
            "src.wat".into(),
            br#"(module (func (export "run") (param i32) (result i32) local.get 0))"#.to_vec(),
        ),
        ("README.md".into(), b"Return argc".to_vec()),
        (
            "example.psy".into(),
            b"return await call('plugin.run',{id:'length',args:[28]})".to_vec(),
        ),
        (
            "cases.json".into(),
            br#"[{"name":"one","case":{"args":[28]},"expect":{"value":1}}]"#.to_vec(),
        ),
    ])
}
fn bundle(files: &Map<String, Vec<u8>>) -> Result<Bundle> {
    Bundle::load(|key, _| files.get(key).cloned().context("undeclared fixture file"))
}
fn sample(id: &str, version: &str, deps: &[(&str, &str)]) -> Release {
    let mut item = bundle(&fixture()).unwrap().release;
    item.id = id.into();
    item.version = version.into();
    item.sha256 = bundle::sha(format!("{id}@{version}").as_bytes());
    item.dependencies = deps
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    item
}
fn roots(id: &str) -> Request {
    let mut r = Request::default();
    r.roots.insert(id.into(), "*".into());
    r
}

#[test]
fn stable_archive_and_machine_metadata() {
    let files = fixture();
    let b = bundle(&files).unwrap();
    let same = bundle(&files).unwrap();
    assert_eq!(b.archive, same.archive);
    let again = Bundle::open(b.archive.clone()).unwrap();
    assert_eq!(b.release, again.release);
    assert_eq!(b.digests(), again.digests());
    let mut edited = files;
    edited.insert("README.md".into(), b"Changed docs".to_vec());
    assert_ne!(b.release.sha256, bundle(&edited).unwrap().release.sha256);
}

#[test]
fn manifest_and_archive_agree_on_the_payload_limit() {
    let mut files = fixture();
    let mut manifest: serde_json::Value = serde_json::from_slice(&files["plugin.json"]).unwrap();
    for n in 4..=255 {
        let path = format!("src/part-{n}.rs");
        manifest["files"].as_array_mut().unwrap().push(json!(path));
        files.insert(path, b"// source".to_vec());
        if n == 254 {
            files.insert("plugin.json".into(), serde_json::to_vec(&manifest).unwrap());
            let packed = bundle(&files).unwrap();
            let reopened = Bundle::open(packed.archive.clone()).unwrap();
            assert_eq!(packed.digests(), reopened.digests());
        }
    }
    files.insert("plugin.json".into(), serde_json::to_vec(&manifest).unwrap());
    assert!(bundle(&files).is_err());
}

#[test]
fn bad_paths_permissions_versions_and_duplicate_files_are_rejected() {
    for bad in [
        "../out",
        "part/../out",
        "/tmp/a",
        "C:\\data",
        "secret/.name",
        "foo//bar",
        "con.txt",
        "aux",
        "com1.rs",
        "ends.",
    ] {
        assert!(bundle::relative(bad).is_err(), "{bad}");
    }
    for edit in [
        "grant",
        "version",
        "duplicates",
        "budget",
        "platform",
        "extra",
        "undeclared",
    ] {
        let mut files = fixture();
        let mut m: Value = serde_json::from_slice(&files["plugin.json"]).unwrap();
        match edit {
            "grant" => m["permissions"] = json!(["result.write"]),
            "version" => m["version"] = json!("1.2.0"),
            "duplicates" => m["files"].as_array_mut().unwrap().push(json!("readme.MD")),
            "budget" => m["resources"]["fuel"] = json!(20000),
            "platform" => m["targets"] = json!(["native"]),
            "extra" => m["installer"] = json!("unsupported"),
            _ => m["wasm"]["entry"] = json!("other.wasm"),
        }
        files.insert("plugin.json".into(), serde_json::to_vec(&m).unwrap());
        assert!(bundle(&files).is_err(), "{edit}");
    }
}

#[test]
fn guest_shader_files_are_expanded_without_loose_runtime_paths() {
    let mut files = fixture();
    let mut m: Value = serde_json::from_slice(&files["plugin.json"]).unwrap();
    m["files"]
        .as_array_mut()
        .unwrap()
        .extend([json!("kernel.wgsl"), json!("draw.wgsl")]);
    m["wasm"]["manifest"]["gpu"] = json!({"abi":1,
        "shaderFiles":{"shared":"kernel.wgsl"},
        "passes":[{"shader":"shared"},{"shader":"shared"},{"sourceFile":"draw.wgsl"}]});
    files.insert("kernel.wgsl".into(), b"@compute".to_vec());
    files.insert("draw.wgsl".into(), b"@fragment".to_vec());
    files.insert("plugin.json".into(), serde_json::to_vec(&m).unwrap());
    let expanded = bundle(&files).unwrap().expanded().unwrap();
    assert_eq!(expanded["gpu"]["shaders"]["shared"], "@compute");
    assert_eq!(expanded["gpu"]["passes"][2]["source"], "@fragment");
    assert!(expanded["gpu"].get("shaderFiles").is_none());
    assert!(expanded["gpu"]["passes"][2].get("sourceFile").is_none());
    for wrong in [
        json!({"shaders":{"shared":"duplicate"},"shaderFiles":{"shared":"kernel.wgsl"}}),
        json!({"passes":[{"source":"inline","sourceFile":"draw.wgsl"}]}),
        json!({"passes":[{"sourceFile":"missing.wgsl"}]}),
    ] {
        m["wasm"]["manifest"]["gpu"] = wrong;
        files.insert("plugin.json".into(), serde_json::to_vec(&m).unwrap());
        assert!(bundle(&files).is_err());
    }
}

#[test]
fn backtracks_highest_versions_when_a_later_root_imposes_constraints() {
    let mut pool = Pool::default();
    for r in [
        sample("alpha", "1.0.0", &[("core", "^1")]),
        sample("omega", "1.0.0", &[("core", "<1.10")]),
        sample("core", "1.2.0", &[]),
        sample("core", "1.10.0", &[]),
        sample("core", "1.5.0", &[]),
        sample("core", "2.0.0", &[]),
    ] {
        pool.add("demo", r).unwrap();
    }
    let mut req = roots("alpha");
    assert_eq!(
        pool.solve(&req).unwrap().picks["core"].release.version,
        "1.10.0"
    );
    req.roots.insert("omega".into(), "*".into());
    let plan = pool.solve(&req).unwrap();
    assert_eq!(plan.order, vec!["core", "alpha", "omega"]);
    assert_eq!(plan.picks["core"].release.version, "1.5.0");
    req.roots.insert("core".into(), "1.2.0".into());
    assert_eq!(
        pool.solve(&req).unwrap().picks["core"].release.version,
        "1.2.0"
    );
    req.roots.insert("core".into(), "2.0.0".into());
    assert!(pool.solve(&req).is_err());
}
#[test]
fn rejects_dependency_cycles_unknown_origins_and_cross_registry_collisions() {
    let mut pool = Pool::default();
    pool.add("one", sample("a", "1.0.0", &[("b", "*")]))
        .unwrap();
    pool.add("one", sample("b", "1.0.0", &[("a", "*")]))
        .unwrap();
    assert!(
        pool.solve(&roots("a"))
            .err()
            .unwrap()
            .to_string()
            .contains("cycle")
    );
    let mut other = sample("c", "1.0.0", &[]);
    pool.add("one", other.clone()).unwrap();
    other.sha256 = "f".repeat(64);
    assert!(pool.add("one", other.clone()).is_err());
    pool.add("two", other.clone()).unwrap();
    let mut req = roots("c");
    assert!(pool.solve(&req).is_err());
    req.force("c", &other.sha256, "two").unwrap();
    assert_eq!(pool.solve(&req).unwrap().picks["c"].registry, "two");
    req.origins.insert("c".into(), "unknown".into());
    assert!(pool.solve(&req).is_err());
}
#[test]
fn skips_unsupported_engine_versions_and_stops_unapproved_permissions() {
    let mut pool = Pool::default();
    let mut incompatible = sample("a", "2.0.0", &[]);
    incompatible.engine = ">=900".into();
    pool.add("local", incompatible).unwrap();
    let mut valid = sample("a", "1.0.0", &[]);
    valid.permissions.insert("time.tick".into());
    pool.add("local", valid).unwrap();
    let plan = pool.solve(&roots("a")).unwrap();
    let old = Lock::new();
    assert_eq!(plan.picks["a"].release.version, "1.0.0");
    for denied in [
        json!({}),
        json!({"allow":{"b":[]}}),
        json!({"allow":{"a":["time.tick","result.write"]}}),
    ] {
        assert!(verify::grant_check(&plan, &old, &denied).is_err());
    }
    verify::grant_check(&plan, &old, &json!({"allow":{"a":["time.tick"]}})).unwrap();
}

#[test]
fn github_transport_reads_pinned_content_and_exact_private_release_id() {
    struct Fixture<'a>(&'a Bundle, bool);
    impl github::Transport for Fixture<'_> {
        fn get(&self, path: &str, accept: &str, n: usize) -> Result<Vec<u8>> {
            let bytes = if let Some(source) =
                path.strip_prefix("repos/team/private/contents/plugins/length/")
            {
                assert_eq!(accept, "application/vnd.github.raw+json");
                let (file, rev) = source.split_once("?ref=").unwrap();
                assert_eq!(rev, "a".repeat(40));
                self.0.files[file].clone()
            } else if path == "repos/team/private/releases/tags/length-v1.0.0" {
                assert_eq!(accept, "application/vnd.github+json");
                serde_json::to_vec(&json!({"tag_name":"length-v1.0.0","draft":false,
                    "assets":[{"name":"length-1.0.0.zip","size":self.0.archive.len(),"id":8427}]}))?
            } else {
                assert_eq!(path, "repos/team/private/releases/assets/8427");
                assert_eq!(accept, "application/octet-stream");
                let mut v = self.0.archive.clone();
                if self.1 {
                    v[30] ^= 16;
                }
                v
            };
            assert!(bytes.len() <= n);
            Ok(bytes)
        }
    }
    let b = bundle(&fixture()).unwrap();
    for corrupt in [true, false] {
        let transport = Fixture(&b, corrupt);
        let remote = github::Remote {
            repo: "team/private",
            commit: &"a".repeat(40),
            prefix: "plugins/length",
            transport: &transport,
        };
        let raw = Bundle::load(|k, n| remote.file(k, n)).unwrap();
        assert_eq!(raw.release, b.release);
        assert_eq!(remote.release(&b.release).is_err(), corrupt);
    }
    assert_eq!(
        github::repository("https://github.com/team/pkg.git").unwrap(),
        "team/pkg"
    );
    for bad in [
        "https://other.test/team/repo",
        "github:a/b/../secret",
        "github://x",
        "github:me/test?ref=other",
    ] {
        assert!(github::repository(bad).is_err());
    }
    assert!(github::commit("main").is_err());
}

#[test]
fn github_transport_falls_back_to_public_https_when_gh_unavailable() {
    use github::Transport;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    struct PublicOnly<'a> {
        bundle: &'a Bundle,
        corrupt: bool,
        preferred: AtomicBool,
        gh_calls: AtomicUsize,
        public_calls: AtomicUsize,
    }
    impl github::Transport for PublicOnly<'_> {
        fn get(&self, _path: &str, _accept: &str, _n: usize) -> Result<Vec<u8>> {
            self.gh_calls.fetch_add(1, Ordering::Relaxed);
            bail!("gh not installed")
        }
        fn get_public(&self, url: &str, n: usize) -> Option<Result<Vec<u8>>> {
            self.public_calls.fetch_add(1, Ordering::Relaxed);
            let rev = "b".repeat(40);
            let raw_prefix = format!("https://raw.githubusercontent.com/team/public/{rev}/plugins/length/");
            let bytes = if let Some(file) = url.strip_prefix(&raw_prefix) {
                self.bundle.files[file].clone()
            } else if url == "https://github.com/team/public/releases/download/length-v1.0.0/length-1.0.0.zip" {
                let mut v = self.bundle.archive.clone();
                if self.corrupt {
                    v[30] ^= 16;
                }
                v
            } else {
                return Some(Err(anyhow::anyhow!("unexpected public URL {url}")));
            };
            Some(github::read_bounded(bytes.as_slice(), n))
        }
        fn prefer_public(&self) {
            self.preferred.store(true, Ordering::Relaxed);
        }
    }
    let b = bundle(&fixture()).unwrap();
    let rev = "b".repeat(40);
    for corrupt in [false, true] {
        let transport = PublicOnly {
            bundle: &b,
            corrupt,
            preferred: AtomicBool::new(false),
            gh_calls: AtomicUsize::new(0),
            public_calls: AtomicUsize::new(0),
        };
        let remote = github::Remote {
            repo: "team/public",
            commit: &rev,
            prefix: "plugins/length",
            transport: &transport,
        };
        let raw = Bundle::load(|k, n| remote.file(k, n)).unwrap();
        assert_eq!(raw.release, b.release);
        assert!(transport.preferred.load(Ordering::Relaxed));
        assert_eq!(remote.release(&b.release).is_err(), corrupt);
        assert!(transport.public_calls.load(Ordering::Relaxed) >= 2);
    }
    assert_eq!(github::read_bounded(&b"abcd"[..], 4).unwrap(), b"abcd");
    assert!(github::read_bounded(&b"abcde"[..], 4).is_err());
    let gh = github::Gh::default();
    for bad_url in [
        "http://github.com/team/public/releases/download/a/b.zip",
        "https://evil.example/team/public/index.json",
    ] {
        assert!(gh.get_public(bad_url, 1024).unwrap().is_err());
    }
}
#[test]
fn mixed_registry_only_skips_absent_manifests() -> Result<()> {
    let dir = std::env::temp_dir().join(format!(
        "pe-mixed-packages-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    fs::create_dir(&dir)?;
    let service = Service {
        state: dir.join("state"),
        ..Service::local()
    };
    let vault = Vault::open(&service)?;
    let source = dir.join("plugins");
    let draft = source.join("draft");
    fs::create_dir_all(&draft)?;
    fs::write(draft.join("build.py"), "# not a package")?;
    let register = |key: &str, layout: &str| {
        catalog::add(
            &vault,
            &service,
            &json!({"source":dir, "id":key, "layout":layout, "requestKey":key}),
        )
    };
    assert!(register("empty", "sources").is_err());
    let package = source.join("length");
    fs::create_dir(&package)?;
    for (file, data) in fixture() {
        fs::write(package.join(file), data)?;
    }
    let mixed = register("mixed", "sources")?;
    assert_eq!(mixed["releases"], 1);
    assert_eq!(mixed["digest"], register("auto", "auto")?["digest"]);
    let marker = draft.join("plugin.json");
    fs::write(&marker, "{")?;
    assert!(register("bad", "sources").is_err());
    fs::write(&marker, &fixture()["plugin.json"])?;
    assert!(register("incomplete", "auto").is_err());
    fs::remove_file(&marker)?;
    fs::create_dir(&marker)?;
    assert!(register("folder", "sources").is_err());
    #[cfg(unix)]
    {
        fs::remove_dir(&marker)?;
        std::os::unix::fs::symlink("missing", &marker)?;
        assert!(register("dangling", "sources").is_err());
    }
    drop(vault);
    fs::remove_dir_all(&dir)?;
    Ok(())
}
/// The resolver can move an indirect package without naming it on the CLI.
/// Permission review has to expose every affected document before the VM runs.
#[test]
fn recook_previews_include_changed_dependencies_and_refuse_unbound_files() -> Result<()> {
    let mut p = world::fixtures::example();
    let mut plan = resolve::Plan {
        picks: Map::new(),
        order: vec![],
    };
    let mut selected = json!({});
    for id in ["root", "dep", "same"] {
        let old = sample(id, "1.0.0", &[]);
        let next = if id == "same" {
            old.clone()
        } else {
            sample(id, "1.1.0", &[])
        };
        let key = format!("source-{id}");
        let digest = bundle::sha(key.as_bytes());
        p.documents
            .insert(key.clone(), json!({"plugin":id,"digest":digest}));
        p.game.package_lock.insert(
            id.into(),
            world::PackagePin {
                version: old.version,
                registry: "local".into(),
                source: None,
                sha256: old.sha256,
                runtime: "0".repeat(64),
                permissions: Set::new(),
                dependencies: Map::new(),
                request: (id != "dep").then(|| "*".into()),
            },
        );
        let play = p.game.host_or_insert();
        play.plugin_inputs.insert(
            id.into(),
            world::plugins::simulation::config::Input {
                version: 1,
                module: "0".repeat(64),
                digest: "a".repeat(64),
                source: Some(key.clone()),
                data: "BA==".into(),
                buffers: Map::new(),
            },
        );
        play.extension_requirements
            .entry(id.into())
            .or_default()
            .input = id == "dep";
        if id != "same" {
            selected[id] =
                json!({"document":key,"sha256":next.sha256,"expected":digest,"method":"create"});
        }
        plan.picks.insert(
            id.into(),
            resolve::Candidate {
                registry: "local".into(),
                release: next,
                source: None,
            },
        );
    }
    let before = world::fingerprint(&p);
    let mut review = json!({});
    let requests = cook::recook::prepare(&p, &plan, &json!({}), &mut review)?;
    assert!(requests.is_empty());
    let rows = &review["activeInputs"];
    assert_eq!(rows.as_object().unwrap().len(), 2);
    assert_eq!(rows["dep"]["required"], true);
    assert_eq!(rows["root"]["required"], false);
    assert!(rows.get("same").is_none());
    assert_eq!(
        cook::recook::prepare(&p, &plan, &json!({"recook":selected}), &mut review)?.len(),
        2
    );
    assert_eq!(review["activeInputs"]["dep"]["requested"], true);
    for (path, value) in [
        ("document", json!("source-root")),
        ("expected", json!("0".repeat(64))),
        ("sha256", json!("1".repeat(64))),
        ("expectedCompiled", json!("short")),
        ("files", json!([])),
        ("args", json!(false)),
        ("input", json!("../blob")),
    ] {
        let mut bad = selected.clone();
        bad["dep"][path] = value;
        assert!(cook::recook::prepare(&p, &plan, &json!({"recook":bad}), &mut json!({})).is_err());
    }
    assert_eq!(world::fingerprint(&p), before);
    Ok(())
}
