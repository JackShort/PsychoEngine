//! Film receipts reference only files in a content-addressed plan directory.
//! Atomic publication of a single frame follows every pass and checksum.
use super::*;
use sha2::{Digest, Sha256};
use std::io::Read;

pub(super) fn put(dir: &Path, name: &str, bytes: &[u8]) -> Result<Value> {
    let path = project::local(dir, name)?;
    project::atomic(path, bytes)?;
    Ok(json!({"path":name,"bytes":bytes.len(),"sha256":pack::sha(bytes)}))
}
pub(super) fn json_file(dir: &Path, name: &str, data: &Value) -> Result<Value> {
    put(dir, name, &serde_json::to_vec(data)?)
}
pub(super) fn check(dir: &Path, name: &str, item: &Value) -> Result<()> {
    ensure!(item["path"] == name, "receipt missing or incorrect");
    let path = project::local(dir, name)?;
    let mut file = fs::File::open(path)?;
    let len = file.metadata()?.len();
    ensure!(item["bytes"] == len && len > 0, "file size mismatch");
    let mut hash = Sha256::new();
    let mut bytes = [0u8; 65536];
    loop {
        let count = file.read(&mut bytes)?;
        if count == 0 {
            break;
        }
        hash.update(&bytes[..count]);
    }
    ensure!(
        item["sha256"] == format!("{:x}", hash.finalize()),
        "checksum mismatch"
    );
    Ok(())
}
pub(super) fn audit_file(dir: &Path, name: &str) -> Result<Value> {
    let bytes = fs::read(project::local(dir, name)?)?;
    Ok(json!({"path":name,"bytes":bytes.len(),"sha256":pack::sha(&bytes)}))
}
/// Share film artifacts with artifact.read/list without exporting them into
/// the playable build or duplicating the entire image sequence in evidence.
pub(super) fn artifact(
    db: &Db,
    revision: &str,
    kind: &str,
    bytes: &[u8],
    meta: Value,
) -> Result<String> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= 64 * 1024 * 1024,
        "film evidence exceeds 64 MiB"
    );
    let digest = world::digest(bytes);
    let path = project::local(&db.root, &format!(".engine/evidence/{digest}"))?;
    if !path.is_file() || world::digest(&fs::read(&path)?) != digest {
        project::atomic(path, bytes)?;
    }
    let id = format!(
        "ev_{}",
        &world::fingerprint(&(&digest, kind, revision, &meta))[..32]
    );
    db.sql.execute("insert or ignore into artifacts(id,digest,kind,size,created,revision,metadata) values(?,?,?,?,?,?,?)",
        rusqlite::params![id,digest,kind,bytes.len(),store::now(),revision,meta.to_string()])?;
    Ok(id)
}
pub(super) fn row_artifact(db: &Db, revision: &str, rows: &Value, op: &str) -> Result<String> {
    artifact(
        db,
        revision,
        "application/json",
        &serde_json::to_vec(rows)?,
        json!({"operation":op}),
    )
}
pub(super) fn ids(p: &Project, dir: &Path, build: &str, take: &Take) -> Result<Value> {
    let meta = project::local(dir, &format!("app-{build}/scenery.json"))?;
    let Some(c) = world::levels::config(p) else { return ids_for(p, &meta); };
    let mut levels = json!({});
    for scene in &take.levels.scenes {
        let id = scene.id().context("missing replay level")?;
        levels[id] = ids_for(scene.project(p), &scene.meta(p,&meta)?)?;
    }
    // Preserve the initial projection at the original location. A frame's
    // dominant geometric pass selects its own dictionary by geometryLevel.
    let mut result = levels[&c.initial].clone();
    ensure!(result.is_object(),"initial film level not recorded");
    result["initial"] = json!(c.initial);
    result["levels"] = levels;
    Ok(result)
}
fn ids_for(p: &Project, meta: &Path) -> Result<Value> {
    let scene: Value = project::json_file(meta)?;
    let mut objects = scene["labels"].clone();
    if !objects.is_object() {
        objects = json!({});
    }
    objects["0"] = json!("background");
    let (mut member, mut group) = (1u32, 0u32);
    for (i, e) in p.scene.entities.iter().enumerate() {
        if e.components.visual.is_some() {
            objects[(2000 + i).to_string()] = json!(e.id);
        }
        if e.components.player.is_some() {
            objects["1"] = json!(e.id);
        }
        if let Some(f) = &e.components.formation {
            for j in 0..f.count {
                let name = format!("{}-{j:02}", e.id);
                objects[member.to_string()] = json!(name);
                if f.kind == world::Role::Cavalry {
                    objects[(10000 + member).to_string()] = json!(format!("{name}/mount"));
                }
                member += 1;
            }
            if f.kind == world::Role::Siege {
                objects[(30000 + group).to_string()] = json!(format!("{}/cart", e.id));
            }
            objects[(40000 + group).to_string()] = json!(format!("{}/banner", e.id));
            group += 1;
        }
    }
    let mut materials = json!({"0":"background"});
    for (i, name) in [
        "base", "ground", "grass", "leaf", "rock", "wood", "metal", "fabric", "team", "flag",
        "badge", "skin", "hair", "fur", "eye", "glow", "shingle", "cliff", "mist", "glass", "cape",
        "sail", "tuft", "pine", "decal", "standard", "imported",
    ]
    .iter()
    .enumerate()
    {
        materials[(1 + i).to_string()] = json!(name);
    }
    for m in scene["materials"].as_array().into_iter().flatten() {
        let slot = m.int("slot", 0)?;
        if slot < 32 {
            materials[(33 + slot).to_string()] = m["id"].clone();
        }
        materials[(65 + slot).to_string()] = m["id"].clone();
    }
    materials[(65 + art::material::MAX_LAYERS).to_string()] = json!("untextured model");
    Ok(json!({"objects":objects,"materials":materials}))
}
pub(super) fn channels(s: &Settings) -> Value {
    let mut map = json!({});
    for name in s.planes() {
        let (format, meaning) = match name {
            "objectId" | "materialId" => {
                ("uint32 ID", "nearest depth-tested surface, see ids.json")
            }
            "motion" => (
                "half X Y",
                "screen pixels since previous frame, right and down positive, zero at cuts",
            ),
            "depth" => (
                "float Z",
                "camera-space metres from half-float raster, zero background",
            ),
            "normal" => ("half X Y Z", "signed world normal, zero background"),
            "albedo" => ("half RGB", "linear base reflectance"),
            "beauty" => (
                "half RGBA",
                "scene-linear sRGB D65 before display mapping, opaque alpha",
            ),
            "atmosphere" => (
                "half RGB",
                "atmospheric in-scattering and sky, excludes secondary screen effects",
            ),
            "direct" => ("half RGB", "direct diffuse before atmosphere"),
            "indirect" => ("half RGB", "dynamic multi-bounce diffuse before atmosphere"),
            "specular" => ("half RGB", "surface reflection before atmosphere"),
            _ => ("half RGB", "surface emission before atmosphere"),
        };
        let filtering = if clock::pass(name).is_ok_and(|v| v.1) {
            "linear shutter and pupil integration"
        } else {
            "single center sample of the dominant view"
        };
        map[name] = json!({"format":format,"meaning":meaning,"filter":filtering});
    }
    map
}
pub(super) fn frame_path(i: u32) -> String {
    format!("frames/{i:06}.json")
}
fn signature(row: &Value, id: &str, frame: u32) -> String {
    if row["receiptVersion"] == 2 {
        world::fingerprint(&(
            id,
            frame,
            &row["files"],
            &row["schedule"],
            &row["reports"],
            &row["sample"],
            &row["timecode"],
        ))
    } else {
        world::fingerprint(&(id, frame, &row["files"], &row["schedule"]))
    }
}
pub(super) fn saved(dir: &Path, id: &str, i: u32) -> Value {
    let mut value: Value = project::local(dir, &frame_path(i))
        .and_then(project::json_file)
        .unwrap_or_default();
    if value["plan"] != id
        || value["frame"] != i
        || value["sample"]["frame"] != i
        || value.get("samplingSeed") != value["sample"].get("samplingSeed")
        || value["seal"] != signature(&value, id, i)
    {
        value = json!({"plan":id,"frame":i,"files":{},"schedule":{},"reports":{}});
    }
    value
}
pub(super) fn seal(row: &mut Value, id: &str, frame: u32) {
    if let Some(n) = row["sample"]["samplingSeed"].as_u64() {
        row["samplingSeed"] = json!(n);
    }
    row["receiptVersion"] = json!(2);
    row["seal"] = json!(signature(row, id, frame));
}
/// Checks can run concurrently. Merge in presentation order so that the
/// first unavailable file and the capped issue list never depend on timing.
#[derive(Default)]
struct Checks {
    checked: usize,
    bytes: u64,
    frames: usize,
    failures: usize,
    issues: Vec<Value>,
}
impl Checks {
    fn inspect(&mut self, dir: &Path, name: &str, item: &Value, extra: Result<()>) {
        match extra.and_then(|_| check(dir, name, item)) {
            Ok(()) => {
                self.checked += 1;
                self.bytes += item["bytes"].as_u64().unwrap_or(0);
            }
            Err(e) => {
                self.failures += 1;
                if self.issues.len() < 48 {
                    self.issues
                        .push(json!({"path":name,"reason":e.to_string()}));
                }
            }
        }
    }
    fn merge(&mut self, next: Self) {
        self.checked += next.checked;
        self.bytes += next.bytes;
        self.frames += next.frames;
        self.failures += next.failures;
        self.issues.extend(
            next.issues
                .into_iter()
                .take(48usize.saturating_sub(self.issues.len())),
        );
    }
    fn frame(dir: &Path, id: &str, p: &Plan, manifest: &Value, i: u32) -> Self {
        let mut report = Self::default();
        let row = saved(dir, id, i);
        let s = &p.settings;
        for name in s
            .planes()
            .flat_map(|k| s.images(i, k))
            .chain(s.review.masks(&p.sequence, i))
        {
            report.inspect(dir, &name, &row["files"][&name], Ok(()));
        }
        if manifest["plan"] == id {
            let history = s.planes().all(|name| {
                let reported = row["reports"][name].get("pluginHistory");
                match (&s.plugin_history,reported) {
                    (None,None)=>true,
                    (Some(expected),Some(entry))=>entry["key"]==expected.key && entry["version"]==expected.version,
                    _=>false,
                }
            });
            report.inspect(
                dir,
                &frame_path(i),
                &manifest["receipts"][i.to_string()],
                if history {Ok(())} else {Err(anyhow::anyhow!("missing or mismatched plugin history receipt"))},
            );
        }
        report.frames = usize::from(report.failures == 0);
        report
    }
}

fn verify_frames(
    dir: &Path,
    id: &str,
    p: &Plan,
    manifest: &Value,
    threads: usize,
    mut heartbeat: impl FnMut() -> Result<()>,
) -> Result<Checks> {
    use std::{
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };
    let mut checks = Checks::default();
    let mut last = Instant::now();
    let mut beat = || -> Result<()> {
        if last.elapsed() >= Duration::from_secs(1) {
            heartbeat()?;
            last = Instant::now();
        }
        Ok(())
    };
    // Small windows keep the issue buffer bounded even for a completely
    // absent 72,000-frame sequence. Only the main thread touches the DB.
    for window in p.settings.frames.chunks(threads * 4) {
        beat()?;
        if threads == 1 || window.len() == 1 {
            for &frame in window {
                beat()?;
                checks.merge(Checks::frame(dir, id, p, manifest, frame));
            }
            continue;
        }
        thread::scope(|scope| -> Result<()> {
            let (tx, rx) = mpsc::channel();
            for group in window.chunks(window.len().div_ceil(threads)) {
                let sender = tx.clone();
                thread::Builder::new().spawn_scoped(scope, move || {
                    for &frame in group {
                        let checked = Checks::frame(dir, id, p, manifest, frame);
                        if sender.send((frame, checked)).is_err() {
                            break;
                        }
                    }
                })?;
            }
            drop(tx);
            let mut parts = Vec::with_capacity(window.len());
            while parts.len() < window.len() {
                beat()?;
                match rx.recv_timeout(Duration::from_millis(250)) {
                    Ok(row) => parts.push(row),
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        bail!("frame verifier exited early")
                    }
                }
            }
            parts.sort_unstable_by_key(|row| row.0);
            for (_, report) in parts {
                checks.merge(report)
            }
            Ok(())
        })?;
    }
    Ok(checks)
}

pub(super) fn verify(db: &Db, id: &str, p: &Plan) -> Result<Value> {
    verify_with_heartbeat(db, id, p, || Ok(()))
}
pub(super) fn verify_with_heartbeat(
    db: &Db,
    id: &str,
    p: &Plan,
    mut heartbeat: impl FnMut() -> Result<()>,
) -> Result<Value> {
    let dir = plan::folder(db, id)?;
    let manifest: Value =
        project::json_file(project::local(&dir, "manifest.json")?).unwrap_or_default();
    let s = &p.settings;
    let samples = p.sequence.sample(s.range[1]) - p.sequence.sample(s.range[0]);
    let threads = std::env::var("ENGINE_CINEMA_VERIFY_THREADS")
        .ok()
        .map(|n| n.parse::<usize>())
        .transpose()?
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get().min(3)));
    ensure!(
        (1..=8).contains(&threads),
        "ENGINE_CINEMA_VERIFY_THREADS must be 1 to 8"
    );
    let threads = threads.min(s.frames.len().max(1));
    let mut checks = verify_frames(&dir, id, p, &manifest, threads, &mut heartbeat)?;
    let mut inspect = |name: &str, item: &Value, extra| checks.inspect(&dir, name, item, extra);
    for name in s.sound() {
        let valid = project::local(&dir, &name)
            .and_then(|path| Ok(fs::read(path)?))
            .and_then(|b| media::validate_wav(&b, samples));
        inspect(&name, &manifest["files"][&name], valid);
    }
    for name in [
        "states.json",
        "ids.json",
        "contact.png",
        "contact.json",
        "mix.json",
        "credits.txt",
    ] {
        if name.starts_with("contact") && !s.has("png")
            || name == "mix.json" && !s.has("wav")
            || name == "credits.txt" && manifest["files"][name].is_null()
        {
            continue;
        }
        inspect(name, &manifest["files"][name], Ok(()));
    }
    if !manifest["files"]["audio.receipt.json"].is_null() {
        inspect(
            "audio.receipt.json",
            &manifest["files"]["audio.receipt.json"],
            Ok(()),
        );
    }
    if !p.engine.ends_with("film-v1.1") {
        inspect("review.json", &manifest["files"]["review.json"], Ok(()));
    }
    let signed = manifest["plan"] == id
        && manifest["build"] == p.build
        && manifest["take"] == p.recording.integrity
        && manifest["samplingSeed"] == json!(s.sampling_seed)
        && manifest["settings"]["samplingSeed"] == json!(s.sampling_seed)
        && manifest["settings"]["pluginHistory"] == json!(s.plugin_history)
        && manifest["device"]["pluginHistory"] == s.plugin_history.as_ref().map_or(Value::Null, |h|
            json!({"version":h.version,"key":h.key,"ticks":h.ticks}))
        && (manifest["sampling"] == sampling::source(s.sampling_seed)
            || s.sampling_seed.is_none() && manifest.get("sampling").is_none())
        && manifest["events"] == p.event_hash
        && manifest["stateHash"] == p.state_hash
        && manifest["frames"] == s.frames.len()
        && manifest["receipts"]
            .as_object()
            .is_some_and(|entries| entries.len() == s.frames.len());
    let Checks {
        frames,
        checked,
        bytes,
        mut failures,
        mut issues,
    } = checks;
    if !signed {
        failures += 1;
        issues.push(json!({"path":"manifest.json","reason":"incomplete or incompatible manifest"}));
    }
    let valid = failures == 0 && frames == s.frames.len();
    let mut result=json!({"plan":id,"valid":valid,"complete":valid,"manifest":format!("{}/manifest.json",plan::root(id)),"build":p.build,
        "frames":frames,"expectedFrames":s.frames.len(),"expectedSamples":if s.has("wav"){samples}else{0},"audio":manifest["audio"],
        "samplingSeed":s.sampling_seed,"sampling":sampling::source(s.sampling_seed),
        "checked":checked,"bytes":bytes,"verificationWorkers":threads,"failures":failures,"issues":issues,"artifact":manifest["artifact"]});
    if let Some(policy)=&s.plugin_history {result["pluginHistory"]=json!(policy);}
    Ok(result)
}
