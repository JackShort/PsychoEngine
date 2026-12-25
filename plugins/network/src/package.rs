//! An optional, immutable presentation package. The authoritative simulation
//! remains the same sealed game used by the host. No network identity, bearer,
//! source project or host path belongs in the installable game directory.
use super::*;
use rusqlite::{OptionalExtension, params};
use std::path::Path;
use std::sync::Arc;

const KIND: &str = "local-network-game";
const NOTICES: &str = "THIRD-PARTY-NOTICES.txt";

fn require_notices(manifest: &Value) -> Result<()> {
    ensure!(
        manifest["files"][NOTICES]["startup"] == false,
        "missing deferred {NOTICES}, rebuild with build.create before exporting"
    );
    Ok(())
}

fn check_notice_link(html: &str, folder: &str, present: bool) -> Result<()> {
    if present || html.contains(r#"<link rel="license""#) {
        ensure!(
            present && html.contains(&format!(r#"<link rel="license" href="{folder}/{NOTICES}">"#)),
            "missing or inconsistent {NOTICES} link and manifest entry"
        );
    }
    Ok(())
}
/// Packages sealed before this file existed do not have it.
const PIPELINES: &str = "pipelines.mjs";
const SHELL: &[(&str, &str)] = &[
    ("network.mjs", "network.mjs"),
    ("network-render.mjs", "network-render.mjs"),
    (PIPELINES, PIPELINES),
    ("network/session.mjs", "network-session.mjs"),
    ("network/controls.mjs", "network-controls.mjs"),
    ("network/effects.mjs", "network-effects.mjs"),
    ("network/style.css", "network.css"),
    ("network/index.html", "index.html"),
];
const CORE: &[&str] = &["player.js", "player_bg.wasm", "world.json", "orders.psbc"];
/// Finished path tiles, which only a streamed world with a budget for them has.
const TILES: &str = world::levels::stream::cooked::FILE;

pub(super) fn gpu_file(name: &str) -> bool {
    if name == "levels.json" {
        return true;
    }
    // Every additional scene lives below exactly one cooked ID. Never
    // resolve an arbitrary subpath supplied by a client.
    let name = if let Some(folder) = name.strip_prefix("levels/") {
        let Some((hash, local)) = folder.split_once('/') else {
            return false;
        };
        if hash.len() != 20
            || !hash
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        {
            return false;
        }
        local
    } else {
        name
    };
    if matches!(name, "scenery.json" | "world.sky" | "background.sky") {
        return true;
    }
    let Some((folder, base)) = name.split_once('/') else {
        return false;
    };
    let ext = match folder {
        "scenery" => ".mesh",
        "materials" => ".mat",
        _ => return false,
    };
    base.ends_with(ext)
        && base.len() <= 256
        && base
            .as_bytes()
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(b))
}
fn cooked(name: &str) -> bool {
    CORE.contains(&name)
        || name == TILES
        || gpu_file(name)
        || matches!(
            name,
            "audio.mjs" | "audio-graphs.mjs" | "audio-worklet.mjs" | "audio-utf8.mjs" | "input.mjs" | "interface.pui" | "credits.txt"
            | NOTICES | "ubuntu-font-license.txt" | "hack-font-license.txt"
        )
        || name
            .strip_prefix("audio/")
            .and_then(|s| s.strip_suffix(".wav"))
            .is_some_and(world::valid_id)
}
fn file_path(db: &Db, raw: &str) -> Result<(String, PathBuf)> {
    let input = Path::new(raw);
    let path = if input.is_absolute() {
        input
            .strip_prefix(&db.root)
            .context("use a project dist path")?
    } else {
        input
    };
    let suffix = path
        .strip_prefix("dist")
        .context("use dist/<multiplayer>")?;
    ensure!(
        suffix.components().next().is_some(),
        "choose a subdirectory under dist"
    );
    let rel = project::portable(path)?;
    let dest = project::local(&db.root, &rel)?;
    Ok((rel, dest))
}
fn read_exact(base: &Path, name: &str, expected: &Value) -> Result<Vec<u8>> {
    let file = project::local(base, name)?;
    let bytes = fs::read(&file).with_context(|| format!("missing network file {name}"))?;
    ensure!(
        expected["bytes"] == bytes.len() && expected["sha256"] == pack::sha(&bytes),
        "network media digest mismatch for {name}"
    );
    Ok(bytes)
}
fn source(db: &Db, cfg: &Config) -> Result<(PathBuf, Value)> {
    let dir = jobs::locate(db, &cfg.build)?;
    let bytes = fs::read(project::local(&dir, "manifest.json")?)?;
    ensure!(
        pack::sha(&bytes) == cfg.seal,
        "network build manifest changed"
    );
    let m: Value = serde_json::from_slice(&bytes)?;
    require_notices(&m)?;
    Ok((project::local(&dir, &format!("app-{}", cfg.build))?, m))
}
fn install(base: &Path, catalog: &mut Value, name: &str, data: &[u8]) -> Result<()> {
    let target = project::local(base, name)?;
    fs::create_dir_all(target.parent().context("package directory required")?)?;
    fs::write(target, data)?;
    catalog[name] =
        json!({"path":name,"type":pack::mime(name),"bytes":data.len(),"sha256":pack::sha(data)});
    Ok(())
}
fn catalog(path: &Path, seal: &str) -> Result<Value> {
    let file = project::local(path, "manifest.json")?;
    let bytes = fs::read(file)?;
    ensure!(
        pack::sha(&bytes) == seal,
        "network package manifest changed"
    );
    let m: Value = serde_json::from_slice(&bytes)?;
    ensure!(
        m["kind"] == KIND && m["schema"] == 1,
        "unknown network package schema"
    );
    let files = m["files"].as_object().context("network package files")?;
    for name in CORE
        .iter()
        .copied()
        .chain(SHELL.iter().map(|(_, name)| *name).filter(|name| *name != PIPELINES))
        .chain(["interface.pui", "input.mjs", "audio.mjs"])
    {
        ensure!(files.contains_key(name), "network package missing {name}");
    }
    for (name, entry) in files {
        ensure!(
            (cooked(name) || SHELL.iter().any(|(_, item)| name.as_str() == *item))
                && entry["path"] == name.as_str(),
            "unexpected network file {name}"
        );
        let data = read_exact(path, name, entry)?;
        if name == "index.html" {
            check_notice_link(std::str::from_utf8(&data)?, ".", files.contains_key(NOTICES))?;
        }
    }
    Ok(m)
}

fn validate(path: &Path, cfg: &Config, seal: &str) -> Result<Value> {
    let m = catalog(path, seal)?;
    ensure!(
        m["handshake"] == cfg.handshake() && m["seats"] == json!(cfg.seats),
        "network package and room require the same build and seat layout"
    );
    Ok(m)
}

/// Resolve a durable release pointer without reopening an expired room.
/// A new listener separately checks the build, seat layout and handshake.
pub(super) fn delivery(db: &Db, raw:&str, build:&str) -> Result<Value> {
    let (rel, path) = file_path(db, raw)?;
    let seal:String = db.sql.query_row(
        "select digest from network_packages where path=? and build=?",
        params![rel,build],|row|row.get(0)
    ).context("export this network package first")?;
    let m=catalog(&path,&seal)?;
    ensure!(m["build"]==build,"network package changed build");
    Ok(json!({"path":rel,"build":build,"manifestSha256":seal,"requiresHost":true}))
}

fn report(rel: &str, cfg: &Config, m: &Value, seal: &str) -> Value {
    let entries = m["files"].as_object().unwrap();
    let bytes = entries
        .values()
        .filter_map(|v| v["bytes"].as_u64())
        .sum::<u64>();
    json!({"path":rel,"build":cfg.build,"revision":cfg.revision,"kind":KIND,
    "manifestSha256":seal,"files":entries.len(),"bytes":bytes,"renderer":m["renderer"],
    "seats":cfg.seats,"requiresHost":true,"verified":true})
}
fn load(db: &Db, cfg: &Config, raw: &str) -> Result<(String, PathBuf, Value, String)> {
    let (rel, path) = file_path(db, raw)?;
    let seal: Option<String> = db
        .sql
        .query_row(
            "select digest from network_packages where path=? and build=?",
            params![rel, cfg.build],
            |r| r.get(0),
        )
        .optional()
        .context("export the network package first")?;
    let seal = seal.context("unknown network package, export it for this build first")?;
    let m = validate(&path, cfg, &seal)?;
    Ok((rel, path, m, seal))
}
/// A standby serves a copy of the host's exported package. The host names
/// the manifest digest, so a copy with any other content is refused here,
/// when the standby starts, and not when it has to take the room over.
pub(super) fn adopt(db: &Db, s: &Session, cfg: &Config, raw: &str, seal: &str) -> Result<()> {
    let (rel, path) = file_path(db, raw)?;
    ensure!(
        seal.len() == 64 && seal.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid network package digest"
    );
    validate(&path, cfg, seal).context("copy the host's exported package into this project first")?;
    let tx = store::transaction(&db.sql)?;
    store::check_active(&tx, s)?;
    tx.execute_batch("create table if not exists network_packages(path text primary key,build text not null,digest text not null)")?;
    tx.execute(
        "insert or replace into network_packages values(?,?,?)",
        params![rel, cfg.build, seal],
    )?;
    tx.commit()?;
    Ok(())
}
pub(super) fn verify(db: &Db, cfg: &Config, a: &Value) -> Result<Value> {
    let (rel, _, m, seal) = load(db, cfg, a.text("path")?)?;
    Ok(report(&rel, cfg, &m, &seal))
}
/// The HUD and event names belong to the game. This optional mapping only
/// adds a local announcement or a cue to a committed game event.
fn effects(raw: Option<&Value>) -> Result<Value> {
    let Some(raw) = raw else { return Ok(json!({})) };
    let values = raw.as_object().context("effects must be an object")?;
    ensure!(values.len() <= 64, "at most 64 committed event bindings");
    for (name, value) in values {
        ensure!(
            world::valid_id(name) && name != "audio",
            "choose a non-audio game event name"
        );
        let map = value
            .as_object()
            .context("expected a presentation effect")?;
        ensure!(
            map.keys()
                .all(|k| matches!(k.as_str(), "cue" | "label" | "durationMs")),
            "unknown event binding option"
        );
        ensure!(
            map.contains_key("label") || map.contains_key("cue"),
            "choose a label or cue"
        );
        if let Some(v) = map.get("cue") {
            ensure!(
                v.as_str().is_some_and(world::valid_id),
                "invalid effect cue"
            )
        }
        if let Some(v) = map.get("label") {
            ensure!(
                v.as_str().is_some_and(|s| !s.is_empty()
                    && s.len() <= 180
                    && !s.chars().any(char::is_control)),
                "invalid effect label"
            )
        }
        if let Some(v) = map.get("durationMs") {
            ensure!(
                v.as_u64().is_some_and(|ms| (250..=5000).contains(&ms)),
                "choose 250 to 5000 ms"
            )
        }
    }
    Ok(raw.clone())
}
/// Optional per-seat menu activation paths initialize local view state. Only
/// presentation commands are applied before entering the authoritative game.
fn seat_menus(raw: Option<&Value>, seats: usize) -> Result<Value> {
    let Some(raw) = raw else { return Ok(json!([])) };
    let paths = raw
        .as_array()
        .context("seatMenus needs a list of local menu paths")?;
    ensure!(paths.len() == seats, "provide one menu path per seat");
    for path in paths {
        let ids = path
            .as_array()
            .context("each seat has a list of node IDs")?;
        ensure!(
            ids.len() <= 8
                && ids
                    .iter()
                    .all(|id| id.as_str().is_some_and(world::valid_id)),
            "each seat can activate up to eight interface nodes"
        );
    }
    Ok(raw.clone())
}
pub(super) fn export(db: &Db, s: &Session, cfg: &Config, a: &Value) -> Result<Value> {
    let menus = seat_menus(a.get("seatMenus"), cfg.seats.len())?;
    let effects = effects(a.get("effects"))?;
    let (rel, dest) = file_path(db, a.text("path")?)?;
    let (app, manifest) = source(db, cfg)?;
    let world: Value = serde_json::from_slice(&read_exact(
        &app,
        "world.json",
        &manifest["files"]["world.json"],
    )?)?;
    ensure!(
        manifest["files"]["interface.pui"].is_object(),
        "network play requires a compiled portable interface"
    );
    if !world["game"]["play"]["levels"].is_null() {
        ensure!(
            manifest["files"]["levels.json"].is_object() && manifest["renderer"] != "planar",
            "network levels require a cooked 3D scene index"
        );
    }
    ensure!(
        world["game"]["play"].is_object(),
        "network player requires a scripted game"
    );
    let parent = dest.parent().context("invalid network destination")?;
    fs::create_dir_all(parent)?;
    let staging = parent.join(store::token(&db.sql, "network_stage")?);
    fs::create_dir(&staging)?;
    let work = (|| -> Result<Value> {
        let mut catalog = json!({});
        for (name, entry) in manifest["files"].as_object().context("invalid build")? {
            if cooked(name) {
                install(
                    &staging,
                    &mut catalog,
                    name,
                    &read_exact(&app, name, entry)?,
                )?;
            }
        }
        let web = pack::root().join("web");
        for (src, name) in SHELL {
            install(&staging, &mut catalog, name, &fs::read(web.join(src))?)?;
        }
        let m = json!({"kind":KIND,"schema":1,"build":cfg.build,"revision":cfg.revision,"project":manifest["project"],
            "handshake":cfg.handshake(),"title":world["game"]["name"],"seats":cfg.seats,
            "renderer":manifest["renderer"].as_str().unwrap_or("spatial"),"presentation":manifest["presentation"],
            "files":catalog,"effects":effects,"seatMenus":menus,"requiresHost":true});
        let data = serde_json::to_vec(&m)?;
        let seal = pack::sha(&data);
        fs::write(staging.join("manifest.json"), data)?;
        validate(&staging, cfg, &seal)?;
        store::once(&db.sql, &s.actor, "network.export", a, |sql| {
            store::check_active(sql, s)?;
            sql.execute_batch("create table if not exists network_packages(path text primary key,build text not null,digest text not null)")?;
            if dest.exists() {
                validate(&dest, cfg, &seal)
                    .context("existing destination differs, use a fresh directory")?;
            } else {
                fs::rename(&staging, &dest)?;
            }
            sql.execute(
                "insert or replace into network_packages values(?,?,?)",
                params![rel, cfg.build, seal],
            )?;
            store::event(
                sql,
                "network.export",
                &s.actor,
                &json!({"build":cfg.build,"manifestSha256":seal}),
            )?;
            Ok(report(&rel, cfg, &m, &seal))
        })
    })();
    if staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    work
}

/// Static runtime bytes have a private loopback URL. Cooked scene assets and
/// portable UI payloads additionally require a current invitation.
pub(super) struct Media {
    public: BTreeMap<String, (&'static str, Arc<[u8]>)>,
    private: BTreeMap<String, Value>,
    directory: PathBuf,
    pub seal: Option<String>,
}
impl Media {
    pub fn new(db: &Db, cfg: &Config, presentation: bool, package: Option<&str>) -> Result<Self> {
        let mut public = BTreeMap::<String, (&'static str, Arc<[u8]>)>::new();
        let mut private = BTreeMap::new();
        let (directory, manifest, seal) = if let Some(raw) = package {
            let (_, path, m, hash) = load(db, cfg, raw)?;
            public.insert(
                "manifest.json".into(),
                ("application/json", serde_json::to_vec(&m)?.into()),
            );
            (path, m, Some(hash))
        } else {
            let (path, m) = source(db, cfg)?;
            let web = pack::root().join("web");
            public.insert(
                "network.mjs".into(),
                ("text/javascript", fs::read(web.join("network.mjs"))?.into()),
            );
            if presentation {
                for name in ["network-render.mjs", PIPELINES] {
                    public.insert(
                        name.into(),
                        ("text/javascript", fs::read(web.join(name))?.into()),
                    );
                }
            }
            let page = r#"<!doctype html><meta charset="utf-8"><title>Local simulation peer</title><link rel="license" href="./THIRD-PARTY-NOTICES.txt"><link rel="icon" href="data:,">"#;
            public.insert("".into(), ("text/html", Arc::from(page.as_bytes())));
            (path, m, None)
        };
        for (name, entry) in manifest["files"]
            .as_object()
            .context("missing build files")?
        {
            if presentation && (gpu_file(name) || package.is_some() && name == "interface.pui") {
                private.insert(name.clone(), entry.clone());
            } else if CORE.contains(&name.as_str()) || name == NOTICES || name == TILES || package.is_some() {
                let data = read_exact(&directory, name, entry)?;
                public.insert(name.clone(), (pack::mime(name), data.into()));
            }
        }
        for name in CORE {
            ensure!(public.contains_key(*name), "missing sealed file {name}")
        }
        if package.is_some() {
            public.insert("".into(), public["index.html"].clone());
        }
        if presentation && manifest["renderer"] != "planar" {
            ensure!(
                private.contains_key("scenery.json")
                    && private.contains_key("scenery/foundation.mesh"),
                "sealed renderer data missing"
            );
        }
        Ok(Self {
            public,
            private,
            directory,
            seal,
        })
    }
    pub fn get(&self, name: &str, active: bool) -> Option<(u16, &'static str, Arc<[u8]>)> {
        if let Some((mime, bytes)) = self.public.get(name) {
            return Some((200, mime, bytes.clone()));
        }
        if active
            && let Some(key) = name.strip_prefix("media/")
            && let Some(item) = self.private.get(key)
        {
            return Some(match read_exact(&self.directory, key, item) {
                Ok(bytes) => (200, pack::mime(key), bytes.into()),
                Err(_) => (409, "text/plain", Arc::from([])),
            });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menu_paths_are_bounded() {
        let valid = json!([["side-1", "begin"], []]);
        assert!(seat_menus(Some(&valid), 2).is_ok());
        assert!(seat_menus(Some(&valid), 1).is_err());
        assert!(seat_menus(Some(&json!([["invalid action"]])), 1).is_err());
        assert!(seat_menus(Some(&json!([[1]])), 1).is_err());
        assert!(
            seat_menus(
                Some(&json!([["a", "b", "c", "d", "e", "f", "g", "h", "i"]])),
                1
            )
            .is_err()
        );
    }
    #[test]
    fn only_cooked_render_assets() {
        assert!(cooked(NOTICES) && cooked("navigation.tiles"));
        assert!(!gpu_file("navigation.tiles"));
        assert!(!cooked("unrelated.txt"));
        for f in [
            "scenery.json",
            "levels.json",
            "levels/0123456789abcdef1023/scenery/foundation.mesh",
            "world.sky",
            "background.sky",
            "levels/0123456789abcdef1023/background.sky",
            "scenery/foundation.mesh",
            "materials/3-512.mat",
        ] {
            assert!(gpu_file(f))
        }
        for f in [
            "scene.json",
            "levels/short/scenery.json",
            "levels/0123456789abcdef1023/../scenery.json",
            "levels/0123456789abcdef1023/actors/script.js",
            "actors/horse.act",
            "assets/private.glb",
            "assets/input.ogg",
            "scenery/raw.png",
            "materials/a.js",
            "scenery/../foundation.mesh",
            "actors/nested/other.act",
        ] {
            assert!(!cooked(f))
        }
    }
}
