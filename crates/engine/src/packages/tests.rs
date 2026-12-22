use super::*;
use bundle::{Bundle, Release};
use resolve::{Pool, Request};

fn fixture() -> Map<String, Vec<u8>> {
    let limits = json!({"fuel":10000,"memoryPages":0,"hostCalls":1,"outputs":0});
    let m = json!({"schema":1,"id":"length","version":"1.0.0","title":"Length","description":"Count arguments",
        "license":"UNLICENSED","engine":scaffold::default_engine_range_for(crate::VERSION),"targets":["headless","web"],"permissions":[],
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
        let play = p.game.play.get_or_insert_with(Default::default);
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

#[test]
fn official_registry_pin_defaults_verifies_and_rejects_conflicts() -> Result<()> {
    assert_eq!(catalog::OFFICIAL.id, "official");
    assert_eq!(
        github::repository(catalog::OFFICIAL.source)?,
        "JackShort/PsychoEngine"
    );
    assert_ne!(
        github::commit(catalog::OFFICIAL.commit)?,
        "0".repeat(40)
    );
    assert_ne!(
        bundle::checksum(catalog::OFFICIAL.sha256)?,
        "0".repeat(64)
    );
    assert_eq!(catalog::OFFICIAL.layout, "index");
    assert_eq!(catalog::OFFICIAL.prefix, "");
    bundle::name(catalog::OFFICIAL.id)?;

    let dir = std::env::temp_dir().join(format!(
        "pe-official-registry-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    let mirror = dir.join("mirror");
    fs::create_dir_all(mirror.join("archives"))?;
    let b = bundle(&fixture())?;
    fs::write(mirror.join(&b.release.archive), &b.archive)?;
    let mut index = catalog::Index::default();
    index.add(&b.release)?;
    let index_bytes = index.bytes()?;
    let index_sha = bundle::sha(&index_bytes);
    fs::write(mirror.join("index.json"), &index_bytes)?;

    let service = Service {
        state: dir.join("state"),
        ..Service::local()
    };

    // Real OFFICIAL pin must reject a mirror whose index digest does not match OFFICIAL.sha256.
    let err = service
        .call(
            "registry.add",
            json!({"official":true,"mirror":mirror,"requestKey":"mismatch-1"}),
        )
        .unwrap_err();
    assert!(
        format!("{err:#}").contains("SHA-256 mismatch"),
        "unexpected error: {err:#}"
    );
    assert_eq!(service.call("registry.list", json!({}))?["count"], 0);

    // Explicit network opt-in stays enforced for official:true.
    for bad in [
        json!({"official":true,"requestKey":"net-1"}),
        json!({"official":true,"online":true,"mirror":mirror,"requestKey":"net-2"}),
    ] {
        let err = service.call("registry.add", bad).unwrap_err();
        assert!(
            format!("{err:#}").contains("online:true"),
            "expected explicit online/mirror error, got: {err:#}"
        );
    }

    // Conflicting explicit overrides with official:true are refused, even if they match OFFICIAL.
    for (field, value) in [
        ("source", json!(catalog::OFFICIAL.source)),
        ("source", json!("github:other/repo")),
        ("commit", json!(catalog::OFFICIAL.commit)),
        ("commit", json!("0".repeat(40))),
        ("sha256", json!(catalog::OFFICIAL.sha256)),
        ("sha256", json!(index_sha)),
        ("prefix", json!("")),
        ("prefix", json!("plugins")),
        ("layout", json!("index")),
        ("layout", json!("package")),
    ] {
        let mut req = json!({"official":true,"online":true,"requestKey":format!("conflict-{field}")});
        req[field] = value;
        let err = service.call("registry.add", req).unwrap_err();
        assert!(
            format!("{err:#}").contains(&format!("omit {field}")),
            "expected conflict refusal for {field}, got: {err:#}"
        );
    }

    // Missing id/source without official:true is rejected; official:false with explicit args still works.
    assert!(
        service
            .call("registry.add", json!({"requestKey":"missing-1"}))
            .is_err()
    );
    assert!(
        service
            .call(
                "registry.add",
                json!({"official":false,"requestKey":"missing-2"})
            )
            .is_err()
    );
    let local_res = service.call(
        "registry.add",
        json!({"official":false,"id":"explicit","source":mirror,"requestKey":"explicit-1"}),
    )?;
    assert_eq!(local_res["id"], "explicit");
    assert_eq!(local_res["digest"], index_sha);

    // Test exact official resolution (mirror + online mock transport) using a pinned fixture descriptor.
    let vault = Vault::open(&service)?;
    let pinned = catalog::PinnedRegistry {
        sha256: &index_sha,
        ..catalog::OFFICIAL
    };

    struct OfficialMock<'a> {
        commit: &'a str,
        index: Vec<u8>,
        bundle: &'a Bundle,
        release_calls: std::sync::atomic::AtomicUsize,
    }
    impl github::Transport for OfficialMock<'_> {
        fn get(&self, path: &str, accept: &str, limit: usize) -> Result<Vec<u8>> {
            let expected_index = format!(
                "repos/JackShort/PsychoEngine/contents/index.json?ref={}",
                self.commit
            );
            let bytes = if path == expected_index {
                assert_eq!(accept, "application/vnd.github.raw+json");
                self.index.clone()
            } else if path == "repos/JackShort/PsychoEngine/releases/tags/length-v1.0.0" {
                self.release_calls
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                assert_eq!(accept, "application/vnd.github+json");
                serde_json::to_vec(&json!({
                    "tag_name":"length-v1.0.0",
                    "draft":false,
                    "assets":[{"name":"length-1.0.0.zip","size":self.bundle.archive.len(),"id":99}]
                }))?
            } else if path == "repos/JackShort/PsychoEngine/releases/assets/99" {
                assert_eq!(accept, "application/octet-stream");
                self.bundle.archive.clone()
            } else {
                bail!("unexpected transport path {path}");
            };
            assert!(bytes.len() <= limit);
            Ok(bytes)
        }
    }

    // Online path: defaults id to "official" and binds to pinned JackShort/PsychoEngine commit + sha256.
    let mock = OfficialMock {
        commit: pinned.commit,
        index: index_bytes.clone(),
        bundle: &b,
        release_calls: std::sync::atomic::AtomicUsize::new(0),
    };
    let online = catalog::add_with(
        &vault,
        &service,
        &json!({"official":true,"online":true,"requestKey":"pin-online-1"}),
        &mock,
        pinned,
    )?;
    assert_eq!(online["id"], "official");
    assert_eq!(online["digest"], index_sha);
    assert_eq!(online["releases"], 1);
    assert_eq!(
        online["source"],
        json!({
            "kind":"github",
            "repository":"JackShort/PsychoEngine",
            "commit":catalog::OFFICIAL.commit,
            "prefix":"",
            "layout":"index",
            "mirror":false
        })
    );
    assert_eq!(
        mock.release_calls.load(std::sync::atomic::Ordering::Relaxed),
        1
    );

    // Repeating official online add when the pinned digest and archives are already in the vault
    // succeeds with zero network traffic (keeps reinstall / pe update instant).
    struct NeverNetwork;
    impl github::Transport for NeverNetwork {
        fn get(&self, path: &str, _accept: &str, _limit: usize) -> Result<Vec<u8>> {
            bail!("unexpected network call for cached official pin: {path}")
        }
    }
    let cached = catalog::add_with(
        &vault,
        &service,
        &json!({"official":true,"online":true,"requestKey":"pin-online-repeat"}),
        &NeverNetwork,
        pinned,
    )?;
    assert_eq!(cached["id"], "official");
    assert_eq!(cached["digest"], index_sha);
    assert_eq!(cached["previous"], index_sha);
    assert_eq!(cached["releases"], 1);

    // Online SHA-256 mismatch fails fast BEFORE downloading any release archive.
    let bad_mock = OfficialMock {
        commit: pinned.commit,
        index: index_bytes.clone(),
        bundle: &b,
        release_calls: std::sync::atomic::AtomicUsize::new(0),
    };
    let wrong_pin = catalog::PinnedRegistry {
        sha256: "0000000000000000000000000000000000000000000000000000000000000000",
        ..pinned
    };
    let err = catalog::add_with(
        &vault,
        &service,
        &json!({"official":true,"online":true,"id":"badpin","requestKey":"pin-bad-1"}),
        &bad_mock,
        wrong_pin,
    )
    .unwrap_err();
    assert!(format!("{err:#}").contains("SHA-256 mismatch"));
    assert_eq!(
        bad_mock
            .release_calls
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );

    // Mirror path with custom registry ID and reserved "local" ID refusal.
    let custom = catalog::add_with(
        &vault,
        &service,
        &json!({"official":true,"id":"firstparty","mirror":mirror,"requestKey":"pin-mirror-1"}),
        &mock,
        pinned,
    )?;
    assert_eq!(custom["id"], "firstparty");
    assert_eq!(custom["digest"], index_sha);
    assert_eq!(custom["source"]["mirror"], true);
    assert_eq!(custom["source"]["commit"], catalog::OFFICIAL.commit);

    assert!(
        catalog::add_with(
            &vault,
            &service,
            &json!({"official":true,"id":"local","mirror":mirror,"requestKey":"pin-local-1"}),
            &mock,
            pinned,
        )
        .is_err()
    );

    drop(vault);
    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn official_registry_cli_parsing_and_schema_contracts() -> Result<()> {
    let parse = |args: &[&str]| -> Result<(String, Value)> {
        let mut op = String::new();
        let mut pretty = false;
        let raw = args.iter().map(|s| (*s).to_string()).collect();
        match crate::registry::parse_cli(raw, &mut op, &mut pretty)? {
            crate::registry::CliAction::Run(run) => Ok((op, run.data)),
            _ => bail!("expected Run action"),
        }
    };

    let (op, data) = parse(&[
        "registry",
        "add",
        "--official",
        "--online",
        "--key",
        "official-1",
    ])?;
    assert_eq!(op, "registry.add");
    assert_eq!(
        data,
        json!({"official":true,"online":true,"key":"official-1"})
    );

    let (op, data) = parse(&[
        "registry",
        "add",
        "custom",
        "--official",
        "--online",
        "--key",
        "official-2",
    ])?;
    assert_eq!(op, "registry.add");
    assert_eq!(
        data,
        json!({"id":"custom","official":true,"online":true,"key":"official-2"})
    );

    let (op, data) = parse(&[
        "registry",
        "add",
        "--official",
        "--mirror",
        "/tmp/snapshot",
        "--key",
        "mirror-1",
    ])?;
    assert_eq!(op, "registry.add");
    assert_eq!(
        data,
        json!({"official":true,"mirror":"/tmp/snapshot","key":"mirror-1"})
    );

    let (op, data) = parse(&[
        "registry",
        "add",
        "--key",
        "order-1",
        "--online",
        "--official",
    ])?;
    assert_eq!(op, "registry.add");
    assert_eq!(
        data,
        json!({"key":"order-1","online":true,"official":true})
    );

    let (op, data) = parse(&[
        "registry.add",
        "--official",
        "--online",
        "--key",
        "dotted-1",
    ])?;
    assert_eq!(op, "registry.add");
    assert_eq!(
        data,
        json!({"official":true,"online":true,"key":"dotted-1"})
    );

    // Passing a positional source alongside --official is parsed and then refused by service.call.
    let (op, data) = parse(&[
        "registry",
        "add",
        "custom",
        "github:other/repo",
        "--official",
        "--online",
        "--key",
        "conflict-cli",
    ])?;
    assert_eq!(op, "registry.add");
    assert_eq!(data["source"], "github:other/repo");
    assert_eq!(data["official"], true);
    let err = Service::local().call(&op, data).unwrap_err();
    assert!(format!("{err:#}").contains("omit source"));

    // Verify command schema, describe example, TypeScript declarations, MCP schema, and DIGEST.
    let cmd = crate::registry::get("registry.add")?;
    let desc = cmd.describe();
    cmd.validate(&desc["examples"][0])?;
    assert_eq!(desc["inputSchema"]["properties"]["official"]["type"], "boolean");
    cmd.validate(&json!({"official":true,"online":true,"requestKey":"k"}))?;
    cmd.validate(&json!({"id":"custom","official":true,"mirror":"/tmp/m","requestKey":"k"}))?;
    assert!(cmd.validate(&json!({"official":"yes","online":true,"requestKey":"k"})).is_err());
    assert!(crate::registry::types().contains("official?: boolean"));
    assert_eq!(crate::registry::DIGEST.len(), 64);

    let bridge = crate::mcp::Bridge::new(
        crate::transport::Client {
            service: Service::local(),
            socket: None,
        },
        vec!["registry".into()],
        true,
        None,
    );
    let tool = bridge
        .list()
        .into_iter()
        .find(|t| t["name"] == "registry_add")
        .context("missing MCP registry_add tool")?;
    assert_eq!(tool["inputSchema"]["properties"]["official"]["type"], "boolean");
    assert_eq!(tool["inputSchema"]["properties"]["local"]["type"], "boolean");
    Ok(())
}

#[test]
fn semver_range_widening_matches_0_2_2_and_0_3_0_and_scaffold_defaults() -> Result<()> {
    assert_eq!(scaffold::default_engine_range_for("0.2.2"), ">=0.2.2, <1.0.0");
    assert_eq!(scaffold::default_engine_range_for("0.3.0"), ">=0.3.0, <1.0.0");
    assert_eq!(
        scaffold::default_engine_range_for("0.3.0-rc.1"),
        ">=0.3.0, <1.0.0"
    );
    assert_eq!(scaffold::default_engine_range_for("1.2.0"), ">=1.2.0, <2.0.0");

    for template in ["integer-v1", "simulation-v2", "gpu"] {
        let files = scaffold::source("sample", "1.0.0", template)?;
        let manifest: Value = serde_json::from_str(&files["plugin.json"])?;
        let range = manifest["engine"].as_str().unwrap();
        assert!(
            range.starts_with(">=") && range.ends_with(", <1.0.0"),
            "unexpected scaffold engine range for {template}: {range}"
        );
        assert!(resolve::matching("0.2.2", range)?);
        assert!(resolve::matching("0.3.0", range)?);
        assert!(resolve::matching("0.9.9", range)?);
        assert!(!resolve::matching("1.0.0", range)?);
    }

    let mut rel = bundle(&fixture())?.release;
    rel.engine = ">=0.1.0, <1.0.0".into();
    assert!(rel.compatible_with("0.1.0"));
    assert!(rel.compatible_with("0.2.2"));
    assert!(rel.compatible_with("0.3.0"));
    assert!(rel.compatible_with("0.9.9"));
    assert!(!rel.compatible_with("0.0.9"));
    assert!(!rel.compatible_with("1.0.0"));

    // Verify every first-party plugin manifest in this checkout accepts both 0.2.2 and 0.3.0.
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut checked = 0usize;
    for entry in fs::read_dir(workspace.join("plugins"))? {
        let path = entry?.path().join("plugin.json");
        if !path.is_file() {
            continue;
        }
        let manifest: Value = serde_json::from_slice(&fs::read(&path)?)?;
        let engine_range = manifest["engine"].as_str().context("missing engine field")?;
        assert!(
            resolve::matching("0.2.2", engine_range)?,
            "{} must match 0.2.2 (got {engine_range})",
            path.display()
        );
        assert!(
            resolve::matching("0.3.0", engine_range)?,
            "{} must match 0.3.0 (got {engine_range})",
            path.display()
        );
        assert!(
            !resolve::matching("1.0.0", engine_range)?,
            "{} should cap below 1.0.0 (got {engine_range})",
            path.display()
        );
        checked += 1;
    }
    assert!(
        checked >= 13,
        "expected all remaining first-party Wasm plugin manifests, found {checked}"
    );
    Ok(())
}

#[test]
fn checkout_default_local_registry_resolution_and_official_coexistence() -> Result<()> {
    fn write_pkg(root: &Path, id: &str, version: &str, readme: &str) -> Result<Bundle> {
        let mut files = fixture();
        let mut m: Value = serde_json::from_slice(&files["plugin.json"])?;
        m["id"] = json!(id);
        m["version"] = json!(version);
        m["engine"] = json!(">=0.1.0, <1.0.0");
        m["wasm"]["manifest"]["version"] = json!(version);
        files.insert("plugin.json".into(), serde_json::to_vec_pretty(&m)?);
        files.insert("README.md".into(), readme.as_bytes().to_vec());
        let dir = root.join("plugins").join(id);
        fs::create_dir_all(&dir)?;
        for (name, bytes) in &files {
            fs::write(dir.join(name), bytes)?;
        }
        Bundle::directory(&dir)
    }

    let dir = std::env::temp_dir().join(format!(
        "pe-checkout-dx-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    fs::create_dir_all(&dir)?;

    // 1. Checkout detection: true for source checkout, false for distribution/sdk/out-of-scope.
    let checkout = dir.join("checkout");
    fs::create_dir_all(&checkout)?;
    fs::write(checkout.join("Cargo.toml"), "[workspace]\n")?;
    let checkout_v2 = write_pkg(&checkout, "length", "2.0.0", "checkout v2")?;

    let dist = dir.join("dist");
    fs::create_dir_all(&dist)?;
    fs::write(dist.join("Cargo.toml"), "[workspace]\n")?;
    fs::write(dist.join("distribution.json"), "{}")?;
    write_pkg(&dist, "length", "2.0.0", "dist")?;

    let sdk = dir.join("sdk");
    fs::create_dir_all(&sdk)?;
    fs::write(sdk.join("Cargo.toml"), "[workspace]\n")?;
    fs::write(sdk.join("sdk.json"), "{}")?;
    write_pkg(&sdk, "length", "2.0.0", "sdk")?;

    let service = Service {
        state: dir.join("state"),
        ..Service::local()
    };
    assert_eq!(
        catalog::checkout_root_in(&checkout, &service),
        Some(crate::project::canonical(&checkout)?)
    );
    assert!(catalog::checkout_root_in(&dist, &service).is_none());
    assert!(catalog::checkout_root_in(&sdk, &service).is_none());

    let restricted = Service {
        scope: Some(dir.join("other")),
        state: dir.join("state"),
        ..Service::local()
    };
    assert!(catalog::checkout_root_in(&checkout, &restricted).is_none());

    // 2. Register an "official" registry snapshot with length@1.0.0 and onlyoff@1.0.0.
    let vault = Vault::open(&service)?;
    let official_dir = dir.join("official-mirror");
    let official_v1 = write_pkg(&official_dir, "length", "1.0.0", "official v1")?;
    let only_official = write_pkg(&official_dir, "onlyoff", "1.0.0", "official only")?;
    let mut official_index = catalog::Index::default();
    official_index.add(&official_v1.release)?;
    official_index.add(&only_official.release)?;
    vault.save(&official_v1)?;
    vault.save(&only_official)?;
    let official_meta = json!({
        "kind": "github",
        "repository": "JackShort/PsychoEngine",
        "commit": catalog::OFFICIAL.commit,
        "prefix": "",
        "layout": "index",
        "mirror": false
    });
    vault.registry(
        catalog::OFFICIAL.id,
        &official_meta,
        &official_index,
        &json!({"requestKey":"seed-official"}),
    )?;

    // 3. In a source checkout with no --registry: auto-prefers checkout's length@2.0.0 (no ambiguity)
    //    while keeping official-only packages discoverable.
    let pool_checkout = Pool::for_request_in(&vault, &json!({}), None, Some(&checkout))?;
    let picked = pool_checkout.solve(&roots("length"))?.picks;
    assert_eq!(picked["length"].registry, catalog::CHECKOUT_ID);
    assert_eq!(picked["length"].release.version, "2.0.0");
    assert_eq!(picked["length"].release.sha256, checkout_v2.release.sha256);

    let picked_off = pool_checkout.solve(&roots("onlyoff"))?.picks;
    assert_eq!(picked_off["onlyoff"].registry, catalog::OFFICIAL.id);

    // 4. Explicit --registry official stays pinned to the exact official snapshot even inside a checkout.
    let pool_official = Pool::for_request_in(
        &vault,
        &json!({"registry": "official"}),
        None,
        Some(&checkout),
    )?;
    let picked_official = pool_official.solve(&roots("length"))?.picks;
    assert_eq!(picked_official["length"].registry, catalog::OFFICIAL.id);
    assert_eq!(picked_official["length"].release.version, "1.0.0");
    assert_eq!(
        picked_official["length"].release.sha256,
        official_v1.release.sha256
    );

    // 5. Explicit --local and --registry checkout both select checkout; conflicting --local + --registry official fails.
    for req in [json!({"local": true}), json!({"registry": "checkout"})] {
        let p = Pool::for_request_in(&vault, &req, None, Some(&checkout))?;
        let plan = p.solve(&roots("length"))?;
        assert_eq!(plan.picks["length"].registry, catalog::CHECKOUT_ID);
        assert_eq!(plan.picks["length"].release.version, "2.0.0");
    }
    assert!(
        Pool::for_request_in(
            &vault,
            &json!({"local": true, "registry": "official"}),
            None,
            Some(&checkout)
        )
        .is_err()
    );

    // 6. Outside a source checkout (installed release binary): stays 100% pinned to official; --local fails.
    let pool_release = Pool::for_request_in(&vault, &json!({}), None, None)?;
    let picked_release = pool_release.solve(&roots("length"))?.picks;
    assert_eq!(picked_release["length"].registry, catalog::OFFICIAL.id);
    assert_eq!(picked_release["length"].release.version, "1.0.0");
    assert!(Pool::for_request_in(&vault, &json!({"local": true}), None, None).is_err());
    assert!(
        Pool::for_request_in(&vault, &json!({"registry": "checkout"}), None, None).is_err()
    );

    // 7. Existing project lock pinned to official@1.0.0 stays strictly pinned even inside checkout.
    let mut existing_lock = Lock::new();
    existing_lock.insert(
        "length".into(),
        world::PackagePin {
            version: official_v1.release.version.clone(),
            registry: catalog::OFFICIAL.id.into(),
            source: Some(resolve::origin(
                &official_v1.release,
                Some((&official_meta, &bundle::sha(&official_index.bytes()?))),
            )?),
            sha256: official_v1.release.sha256.clone(),
            runtime: "0".repeat(64),
            permissions: Set::new(),
            dependencies: Map::new(),
            request: Some("*".into()),
        },
    );
    let pool_with_lock =
        Pool::for_request_in(&vault, &json!({}), Some(&existing_lock), Some(&checkout))?;
    let mut req_keep = Request::installed(existing_lock.clone());
    req_keep.roots.insert("onlyoff".into(), "*".into());
    let plan_keep = pool_with_lock.solve(&req_keep)?;
    assert_eq!(plan_keep.picks["length"].registry, catalog::OFFICIAL.id);
    assert_eq!(
        plan_keep.picks["length"].release.sha256,
        official_v1.release.sha256
    );

    // 8. CLI parsing and schema contracts for --local.
    let parse = |args: &[&str]| -> Result<(String, Value)> {
        let mut op = String::new();
        let mut pretty = false;
        let raw = args.iter().map(|s| (*s).to_string()).collect();
        match crate::registry::parse_cli(raw, &mut op, &mut pretty)? {
            crate::registry::CliAction::Run(run) => Ok((op, run.data)),
            _ => bail!("expected Run action"),
        }
    };
    let (op, data) = parse(&["registry", "add", "--local", "--key", "local-1"])?;
    assert_eq!(op, "registry.add");
    assert_eq!(data, json!({"local": true, "key": "local-1"}));
    crate::registry::get("registry.add")?.validate(&json!({"local": true, "requestKey": "k"}))?;

    let (op, data) = parse(&["plugin", "install", "ocean", "--local", "--dry-run"])?;
    assert_eq!(op, "plugin.package.install");
    assert_eq!(data, json!({"id": "ocean", "local": true, "dryRun": true}));

    // Conflicting --official and --local is refused.
    let err = service
        .call(
            "registry.add",
            json!({"official": true, "local": true, "online": true, "requestKey": "both-1"}),
        )
        .unwrap_err();
    assert!(format!("{err:#}").contains("not both"));

    drop(vault);
    fs::remove_dir_all(&dir)?;
    Ok(())
}
