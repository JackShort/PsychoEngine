use super::*;
/// The host program below a revision's home. Copies need its full Windows name.
pub(super) const HOST: &str = if cfg!(windows) { "target/release/engine.exe" } else { "target/release/engine" };
pub(super) fn command(home: &Path, state: &Path) -> Command {
    let mut c = Command::new(home.join(HOST));
    c.current_dir(home)
        .env("ENGINE_HOME", home)
        .env("ENGINE_STATE", state)
        .env_remove("ENGINE_SOCKET");
    c
}
fn cargo(home: &Path, cache: &Path, wasm: bool) -> Result<Command> {
    let mut c = Command::new("cargo");
    c.current_dir(home)
        .env("CARGO_TARGET_DIR", cache)
        .env("CARGO_ENCODED_RUSTFLAGS", remap::flags(cache, wasm)?)
        .env("CARGO_NET_OFFLINE", "true")
        .env_remove("ENGINE_SOCKET")
        .env_remove("ENGINE_HOME")
        .env_remove("ENGINE_STATE")
        .arg("build")
        .arg("--locked")
        .arg("--offline");
    Ok(c)
}
fn identity(program: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(program).args(args).output()?;
    ensure!(out.status.success(), "{program} must be available");
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}
pub(super) fn toolchain() -> Result<Value> {
    Ok(
        json!({"rustc":identity("rustc",&["-vV"])?,"cargo":identity("cargo",&["-V"])?,
        "bindgen":identity("wasm-bindgen",&["--version"])?,"target":"wasm32-unknown-unknown",
        "sourcePaths":"remap1","wasmNames":false,"profile":"web","host":"release","os":std::env::consts::OS,"arch":std::env::consts::ARCH}),
    )
}
fn logged(c: &mut Command, dir: &Path, name: &str) -> Result<u128> {
    let t = Instant::now();
    let dest = path(dir, &format!("{name}.log"))?;
    let f = fs::File::create(&dest)?;
    let status = c
        .stdout(f.try_clone()?)
        .stderr(f)
        .status()
        .with_context(|| format!("run {name}"))?;
    ensure!(status.success(), "{name} failed, see {}", dest.display());
    Ok(t.elapsed().as_millis())
}
pub(super) fn parsed(c: &mut Command) -> Result<Value> {
    let out = c.output()?;
    let body = String::from_utf8_lossy(&out.stdout);
    ensure!(
        out.status.success(),
        "child failed: {} {}",
        body.chars().take(1024).collect::<String>(),
        String::from_utf8_lossy(&out.stderr)
            .chars()
            .take(1024)
            .collect::<String>()
    );
    Ok(serde_json::from_slice(&out.stdout).context("child did not return JSON")?)
}
struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        if self.0.exists() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
impl Workspace {
    pub(super) fn compile(&self, args: &Value) -> Result<Value> {
        self.verify_base()?;
        let choice = args.opt("source").unwrap_or("edit");
        ensure!(
            matches!(choice, "edit" | "upstream"),
            "choose an upstream or edit snapshot"
        );
        let dir = path(&self.dir, choice)?;
        let files = tree(&dir)?;
        let source = seal(&files)?;
        ensure!(
            source == args.text("expect")?,
            "source changed, inspect fork status before compiling"
        );
        ensure!(
            files.contains_key("Cargo.lock")
                && !files
                    .keys()
                    .any(|k| k.starts_with("target/") || k.starts_with(".git/")),
            "build a locked, source-only checkout"
        );
        let toolchain = toolchain()?;
        let tag = format!("{}-{}", now(), std::process::id());
        let log = path(&self.dir, &format!("logs/{tag}"))?;
        fs::create_dir(&log)?;
        let temp = path(&self.dir, &format!("revisions/.stage-{tag}"))?;
        fs::create_dir(&temp)?;
        let stage = Temp(temp);
        let home = stage.0.join("home");
        source::copy(&dir, &home, &files)?;
        let game = stage.0.join("game");
        let origin = self.dir.join("project");
        source::copy(&origin, &game, &tree(&origin)?)?;
        let cache = self.dir.join("cache");
        let host = logged(
            cargo(&home, &cache, false)?.args(["--release", "-p", "engine"]),
            &log,
            "host",
        )?;
        let web = logged(
            cargo(&home, &cache, true)?.args([
                "--profile",
                "web",
                "--target",
                "wasm32-unknown-unknown",
                "-p",
                "player",
            ]),
            &log,
            "player",
        )?;
        ensure!(
            tree(&home)? == files,
            "build mutated source while compiling"
        );
        let client = home.join("target/client");
        fs::create_dir_all(&client)?;
        let bind = logged(
            Command::new("wasm-bindgen")
                .args([
                    "--target",
                    "web",
                    "--no-typescript",
                    "--remove-name-section",
                    "--out-name",
                    "player",
                    "--out-dir",
                ])
                .arg(&client)
                .arg(cache.join("wasm32-unknown-unknown/web/player.wasm")),
            &log,
            "bindgen",
        )?;
        fs::create_dir(home.join("target/release"))?;
        // The macOS linker can record absolute OSO paths even with Rust
        // source remapping. Strip a copy, leaving the build cache untouched.
        #[cfg(target_os = "macos")]
        logged(
            Command::new("strip")
                .args(["-S", "-x", "-o"])
                .arg(home.join(HOST))
                .arg(cache.join("release/engine")),
            &log,
            "strip",
        )?;
        #[cfg(not(target_os = "macos"))]
        fs::copy(
            cache.join("release").join(format!("engine{}", std::env::consts::EXE_SUFFIX)),
            home.join(HOST),
        )?;
        remap::verify(&cache, &home.join(HOST))?;
        remap::verify(&cache, &client.join("player_bg.wasm"))?;
        let state = log.join("state");
        let version = parsed(command(&home, &state).arg("--version"))?;
        ensure!(
            version["api"] == self.base.host_api,
            "engine API incompatible with project"
        );
        let host_version = semver::Version::parse(version.text("engine")?)?;
        let compatible = format!("^{}", self.base.engine);
        ensure!(
            semver::VersionReq::parse(&compatible)?.matches(&host_version),
            "incompatible engine version"
        );
        let start = Instant::now();
        let exported = parsed(command(&home, &state).arg("export").arg(&game))?;
        let verify = pack::verify(&game.join("dist/web"))?;
        ensure!(
            verify["build"] == exported["build"],
            "inconsistent game export"
        );
        let mut routes = Map::new();
        for route in &self.base.routes {
            let data = parsed(
                command(&home, &state)
                    .arg("dev.route")
                    .arg(&game)
                    .arg("--route")
                    .arg(route),
            )?;
            ensure!(
                data["verdict"] == "pass",
                "route {route} failed its native regression check"
            );
            routes.insert(
                route,
                json!({"checks":data["checks"],"recording":data["recording"]}),
            );
        }
        let run = start.elapsed().as_millis();
        let runtime = tree(&home.join("target"))?;
        let receipt = json!({"schema":SCHEMA,"upstream":self.base.source,"project":self.base.project,
            "source":source,"patch":source::changes(&tree(&self.dir.join("upstream"))?,&files),"toolchain":toolchain,
            "lock":files["Cargo.lock"],"pluginLock":self.base.plugin_lock,"engine":version,"compatibility":compatible,
            "saveSchema":self.base.save_schema,"runtime":runtime,"routes":routes,
            "build":verify["build"],"manifest":verify["manifestSha256"]});
        let id = seal(&receipt)?;
        let dest = self.revision(&id)?;
        let durations = json!({"host":host,"web":web,"bindings":bind,"exportAndRoutes":run});
        save_json(log.join("times.json"), &durations)?;
        save_json(stage.0.join("revision.json"), &receipt)?;
        let reused = dest.exists();
        if !reused {
            fs::rename(&stage.0, &dest)?
        }
        Ok(json!({"id":id,"log":log,"ms":durations,"reused":reused,"revision":self.verify(&id)?}))
    }
    pub(super) fn verify(&self, id: &str) -> Result<Value> {
        let rev = self.revision(id)?;
        let manifest = read(&rev, "revision.json")?;
        ensure!(
            seal(&manifest)? == id && manifest["schema"] == SCHEMA,
            "revision receipt mismatch"
        );
        ensure!(
            manifest["upstream"] == self.base.source
                && manifest["project"] == self.base.project
                && manifest["pluginLock"] == self.base.plugin_lock
                && manifest["saveSchema"] == self.base.save_schema,
            "revision belongs to another project or upstream"
        );
        let home = path(&rev, "home")?;
        let mut code = tree(&home)?;
        let mut bins = Files::new();
        code.retain(|name, digest| match name.strip_prefix("target/") {
            Some(k) => {
                bins.insert(k.to_string(), digest.clone());
                false
            }
            None => true,
        });
        ensure!(
            manifest["source"] == seal(&code)? && manifest["runtime"] == json!(bins),
            "source, tool or compiled runtime has changed since build"
        );
        let game = path(&rev, "game")?;
        let p = project::read(&game)?;
        ensure!(
            seal(&source::game(&game, &p)?)? == self.base.project,
            "project changed in pinned revision"
        );
        let check = pack::verify(&path(&game, "dist/web")?)?;
        ensure!(
            check["manifestSha256"] == manifest["manifest"] && check["build"] == manifest["build"],
            "export changed in pinned revision"
        );
        Ok(manifest)
    }
    pub(super) fn run(&self, args: &Value) -> Result<Value> {
        let pin = self.pin_state()?;
        let id = pin
            .text("active")
            .context("select a qualified revision first")?;
        ensure!(
            id == args.text("expect")?,
            "active engine changed since review"
        );
        let info = self.location(id)?;
        let mut c = command(
            Path::new(info.text("home")?),
            Path::new(info.text("state")?),
        );
        match args.opt("operation").unwrap_or("dev.route") {
            "dev.route" => {
                c.arg("dev.route")
                    .arg(info.text("project")?)
                    .arg("--route")
                    .arg(args.text("route")?);
            }
            "verify" => {
                c.arg("verify").arg(info.text("export")?);
            }
            "version" => {
                c.arg("--version");
            }
            _ => bail!(
                "choose dev.route, verify or version. Use the selected CLI with the reported home for authoring."
            ),
        }
        Ok(json!({"id":id,"build":info["build"],"result":parsed(&mut c)?}))
    }
}
