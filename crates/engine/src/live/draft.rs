//! What a running game needs to show a change before its build is finished.
//!
//! A change of places and colours changes one file of a build, `world.json`. A draft is that file
//! and a manifest, with the ID that the whole build will have. All other files are those of `base`,
//! a finished build. A draft is in no list of builds, and nothing but a running game takes it. Its
//! build is made afterwards, and shows whether the ID was right.
use super::*;
use std::collections::BTreeSet;
use world::{Components, Entity, Project, Visual};

/// Drafts that a project keeps. A game only goes back to the one that it shows.
const KEPT: usize = 8;

/// The build of `revision` as far as a game needs it that runs `from`, or why it needs all of it.
pub(super) fn draft(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    s.require("execute")?;
    let revision = crate::runner::resolve(db, s, &json!({"revision":a.text("revision")?}))?;
    let running = Snapshot::read(db, a.text("fromBuild")?)?;
    let base = match running.manifest.opt("base") {
        Some(base) => Snapshot::read(db, base)?,
        None => running,
    };
    let next = store::read(&db.sql, &revision)?;
    let whole = |why: &str| Ok(json!({"revision":revision,"draft":false,"reason":why}));
    let Some(parts) = Parts::read(&base.path)? else {
        return whole("the build that runs was made by an earlier engine");
    };
    if let Some(why) = obstacle(&base.project, &next, parts.coarse) {
        return whole(why);
    }
    let program = project::compile(&next)?;
    if pack::sha(&program) != base.manifest["files"]["orders.psbc"]["sha256"] {
        return whole("the scripts changed");
    }
    let world = project::strip_world(&next, &db.root)?;
    let bytes = serde_json::to_vec(&world)?;
    let Some(build) = parts.with_world(&base.manifest, &next, &bytes)? else {
        return whole("the build that runs has another player");
    };
    let from = base.manifest.text("build")?;
    let mut manifest = base.manifest.clone();
    manifest["build"] = json!(build);
    manifest["base"] = json!(from);
    manifest["scene"] = json!(world::fingerprint(&world));
    for (name, item) in manifest["files"].as_object_mut().context("missing files")? {
        item["path"] = json!(format!("app-{build}/{name}"));
    }
    manifest["files"][WORLD] = json!({"path":format!("app-{build}/{WORLD}"),"sha256":pack::sha(&bytes),
        "bytes":bytes.len(),"transfer":bytes.len(),"startup":true,"type":pack::mime(WORLD)});
    let manifest = serde_json::to_vec(&manifest)?;

    let folder = place(db, &build)?;
    project::atomic(folder.join(format!("app-{build}")).join(WORLD), &bytes)?;
    project::atomic(folder.join("manifest.json"), &manifest)?;
    db.sql.execute(
        "insert or replace into development_drafts values(?,?,?,?,?)",
        params![build, revision, from, pack::sha(&manifest), store::now()],
    )?;
    tidy(db, KEPT)?;
    Ok(json!({"revision":revision,"draft":true,"build":build,"base":from}))
}
const WORLD: &str = "world.json";

fn place(db: &Db, build: &str) -> Result<PathBuf> {
    ensure!(build.len() == 20 && build.bytes().all(|b| b.is_ascii_hexdigit()), "invalid build id");
    project::local(&db.root, &format!(".engine/drafts/{build}"))
}
/// Remove all but the newest drafts.
pub(super) fn tidy(db: &Db, kept: usize) -> Result<()> {
    let mut query = db.sql.prepare("select id from development_drafts order by rowid desc limit -1 offset ?")?;
    let old = query.query_map([kept as i64], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for id in old {
        let _ = fs::remove_dir_all(place(db, &id)?);
        db.sql.execute("delete from development_drafts where id=?", [&id])?;
    }
    Ok(())
}
/// The folder and the manifest of a draft whose build is not finished.
pub(super) fn find(db: &Db, build: &str) -> Result<Option<(PathBuf, Vec<u8>)>> {
    db.sql.execute_batch(JOURNAL)?;
    let sealed: bool = db.sql.query_row("select exists(select 1 from build_seals where id=?)", [build], |r| r.get(0))?;
    let seal: Option<String> =
        db.sql.query_row("select seal from development_drafts where id=?", [build], |r| r.get(0)).optional()?;
    let Some(seal) = seal.filter(|_| !sealed) else { return Ok(None) };
    let folder = place(db, build)?;
    let bytes = fs::read(folder.join("manifest.json"))?;
    ensure!(pack::sha(&bytes) == seal, "the draft of build {build} changed on the drive");
    Ok(Some((folder, bytes)))
}
/// The revision that a build or a draft was last made for.
pub(super) fn revision(db: &Db, build: &str) -> Result<String> {
    Ok(db.sql.query_row(
        "select revision from (select revision,created,0 as draft,rowid as n from builds where id=?1
         union all select revision,created,1,rowid from development_drafts where id=?1)
         order by created desc,draft desc,n desc limit 1",
        [build],
        |r| r.get(0),
    )?)
}

/// The digest of every file of a build, from which its ID is made. The build keeps them beside its
/// files, because reading a large one again takes a second.
pub(crate) struct Parts {
    /// Rays see some models coarser than they are drawn. How coarse depends on their scale.
    pub coarse: bool,
    pub digests: Vec<[u8; 32]>,
}
impl Parts {
    const FILE: &str = "parts.b3";
    const MARK: &[u8] = b"pe-parts-1";
    pub fn write(&self, build: &std::path::Path) -> Result<()> {
        let bytes = [Self::MARK, &[u8::from(self.coarse)], self.digests.as_flattened()].concat();
        fs::write(build.join(Self::FILE), bytes)?;
        Ok(())
    }
    fn read(build: &std::path::Path) -> Result<Option<Self>> {
        let bytes = match fs::read(build.join(Self::FILE)) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            read => read?,
        };
        let Some((coarse, digests)) = bytes.strip_prefix(Self::MARK).and_then(<[u8]>::split_first) else { return Ok(None) };
        let (digests, rest) = digests.as_chunks::<32>();
        Ok(rest.is_empty().then(|| Self { coarse: *coarse != 0, digests: digests.to_vec() }))
    }
    /// The ID of the same build with another world. None if this engine would make another page
    /// around the same files.
    fn with_world(&self, manifest: &Value, next: &Project, world: &[u8]) -> Result<Option<String>> {
        let mut names = manifest["files"].as_object().context("missing files")?.keys().collect::<Vec<_>>();
        names.sort();
        let template = pack::template(next)?;
        let build = manifest.text("build")?;
        let same = names.len() == self.digests.len()
            && manifest["wire"] == pack::WIRE_FORMAT
            && manifest["version"] == crate::VERSION
            && manifest["target"] == next.budgets().target.as_str()
            && manifest["entry"]["sha256"] == pack::sha(pack::page(&template, build, next).as_bytes());
        let parts = names.into_iter().zip(&self.digests).map(|(name, digest)| {
            (name.as_str(), if name == WORLD { *blake3::hash(world).as_bytes() } else { *digest })
        });
        Ok(same.then(|| pack::identity(&template, next.budgets().is_native(), parts)))
    }
}

/// Why more than the world may differ between the builds of two projects, or None. When in doubt
/// there is a reason, and the build behind a draft finds what this misses.
fn obstacle(old: &Project, new: &Project, coarse: bool) -> Option<&'static str> {
    if world::levels::config(new).is_some() {
        return Some("the project has levels");
    }
    if new.assets.values().any(|a| a.format == crate::baked_light::FORMAT) {
        return Some("the project has baked light");
    }
    let bare = |p: &Project| {
        // An instance only says how its entities came about. They are here themselves.
        let scene = world::Scene { entities: vec![], instances: Default::default(), places: Default::default(), ..p.scene.clone() };
        Project { scene, ..p.clone() }
    };
    let (was, now) = (&old.scene.entities, &new.scene.entities);
    if was.len() != now.len() || bare(old) != bare(new) {
        return Some("more than places and colours changed");
    }
    let mut moved = BTreeSet::new();
    for (a, b) in was.iter().zip(now).filter(|(a, b)| a != b) {
        if !alike(a, b) {
            return Some("more than places and colours changed");
        }
        let (from, to) = (&a.components.transform, &b.components.transform);
        if coarse && (from.rotation != to.rotation || from.scale != to.scale || !same_axes(&a.components, &b.components)) {
            return Some("rays see its models as coarse as their scale allows");
        }
        if from != to {
            moved.insert(b.id.as_str());
        }
    }
    // These go into the geometry and the light that all objects share.
    let shared = |c: &Components| c.prop.is_some() || c.light.is_some() || c.clearing.is_some() || !c.plugin_data.is_empty();
    let carried = |e: &Entity| {
        std::iter::successors(Some(e), |e| new.by_id(e.parent.as_deref()?)).take(now.len()).any(|e| moved.contains(e.id.as_str()))
    };
    if !moved.is_empty() && now.iter().any(|e| shared(&e.components) && carried(e)) {
        return Some("what moved is part of the shared geometry or light");
    }
    None
}
/// Whether two states of an object differ at most in its place and in how its surfaces look.
fn alike(a: &Entity, b: &Entity) -> bool {
    fn plain(v: &Visual) -> Visual {
        let d = Visual::default();
        Visual {
            translation: d.translation, rotation: d.rotation, scale: d.scale,
            color: d.color, roughness: d.roughness, metallic: d.metallic,
            parts: v.parts.iter().map(plain).collect(),
            ..v.clone()
        }
    }
    let bare = |e: &Entity| {
        let mut e = e.clone();
        e.components.transform = Default::default();
        e.components.visual = e.components.visual.as_ref().map(plain);
        e
    };
    bare(a) == bare(b)
}
/// Whether the parts of an object are turned and scaled as before.
fn same_axes(a: &Components, b: &Components) -> bool {
    fn same(a: &Visual, b: &Visual) -> bool {
        a.rotation == b.rotation && a.scale == b.scale && a.parts.iter().zip(&b.parts).all(|(a, b)| same(a, b))
    }
    a.visual.as_ref().zip(b.visual.as_ref()).is_none_or(|(a, b)| same(a, b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    struct Folder(PathBuf);
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn scene() -> Project {
        let mut p = project::template("blank").unwrap();
        let mut put = |id: &str, parent: Option<&str>, components: Value| {
            p.scene.entities.push(serde_json::from_value(json!({"id":id,"name":id,"parent":parent,"components":components})).unwrap());
        };
        put("desk", None, json!({"Transform":{"translation":[1,0.4,0]},"Visual":{"kind":"box","size":[1.6,0.8,0.8],"color":"#b5723c","gi":true}}));
        put("lamp", Some("desk"), json!({"Transform":{"translation":[0,0.5,0]},"Visual":{"kind":"group","parts":[
            {"kind":"sphere","size":[0.2,0.2,0.2]},{"kind":"box","size":[0.1,0.3,0.1],"bevel":0.02}]}}));
        put("crate", None, json!({"Transform":{"translation":[2,0.5,3]},"Visual":{"kind":"box","bevel":0.03,"gi":true}}));
        put("rock", None, json!({"Transform":{"translation":[4,0,1]},"Prop":{"kind":"rock"}}));
        put("post", None, json!({"Transform":{"translation":[-3,1,0]},"Visual":{"kind":"box"}}));
        put("glow", Some("post"), json!({"Transform":{"translation":[0,1,0]},"Light":{"color":"#ffffff","lumens":400,"radius":6}}));
        p
    }
    /// A whole build, as `build.create` makes it with a player that nothing here starts.
    fn whole(p: &Project, root: &std::path::Path, name: &str) -> (Value, Vec<u8>, Parts) {
        let web = pack::root().join("web");
        let mut files: BTreeMap<String, Vec<u8>> = fs::read_dir(&web).unwrap().flatten()
            .filter(|e| e.path().is_file())
            .map(|e| (e.file_name().into_string().unwrap(), fs::read(e.path()).unwrap()))
            .filter(|(name, _)| ["mjs", "css", "svg", "woff2", "txt"].iter().any(|x| name.ends_with(x)) || name == "platform.html" || name == "arcade.html")
            .collect();
        files.insert("player.js".into(), b"export {}".to_vec());
        files.insert("player_bg.wasm".into(), b"player".to_vec());
        let (dest, steps) = (root.join(name), pack::Steps::default());
        pack::export_incremental(p, root, &dest, files, None, &steps).unwrap();
        let manifest: Value = project::json_file(dest.join("manifest.json")).unwrap();
        let world = fs::read(dest.join(manifest["files"][WORLD]["path"].as_str().unwrap())).unwrap();
        steps.parts.into_inner().unwrap().unwrap().write(&dest).unwrap();
        (manifest, world, Parts::read(&dest).unwrap().unwrap())
    }

    #[test]
    fn a_draft_has_the_id_and_the_files_of_the_whole_build() {
        let folder = Folder(std::env::temp_dir().join(format!("engine-draft-{}", std::process::id())));
        fs::create_dir_all(&folder.0).unwrap();
        let old = scene();
        let (base, _, parts) = whole(&old, &folder.0, "base");
        let set = |id: &str, change: &dyn Fn(&mut Components)| {
            let mut p = old.clone();
            change(&mut p.scene.entities.iter_mut().find(|e| e.id == id).unwrap().components);
            p
        };
        let looks = [
            ("moved", set("desk", &|c| c.transform.translation = [2., 1., -3.])),
            ("turned", set("desk", &|c| c.transform.rotation = [0., 0.6, 0., 0.8])),
            ("scaled", set("crate", &|c| { c.transform.rotation = [0., 0.6, 0., 0.8]; c.transform.scale = [2., 1., 0.5]; })),
            ("painted", set("post", &|c| { let v = c.visual.as_mut().unwrap(); v.color = "#1658ff".into(); v.roughness = 0.2; v.metallic = 1.; })),
            ("a part", set("lamp", &|c| { let v = &mut c.visual.as_mut().unwrap().parts[1]; v.translation = [0., 2., 0.]; v.color = "#00ff00".into(); })),
        ];
        for (name, next) in looks {
            assert_eq!(obstacle(&old, &next, false), None, "{name}");
            let (built, world, digests) = whole(&next, &folder.0, name);
            let short = serde_json::to_vec(&project::strip_world(&next, &folder.0).unwrap()).unwrap();
            assert!(short == world, "{name}: the world is the same");
            assert_eq!(parts.with_world(&base, &next, &short).unwrap().as_deref(), built["build"].as_str(), "{name}");
            assert_ne!(built["build"], base["build"], "{name}");
            for (file, item) in built["files"].as_object().unwrap() {
                assert_eq!(item["sha256"] == base["files"][file]["sha256"], file != WORLD, "{name}: {file}");
            }
            assert_eq!(digests.digests.len(), parts.digests.len());
        }

        // What goes into files that all objects share takes a whole build.
        let more = [
            set("rock", &|c| c.transform.translation[0] = 5.),
            set("post", &|c| c.transform.translation[0] = 5.),
            set("desk", &|c| c.visual.as_mut().unwrap().bevel = 0.05),
            set("desk", &|c| c.visual.as_mut().unwrap().size = [1., 1., 1.]),
            Project { scripts: Default::default(), ..old.clone() },
            { let mut p = old.clone(); p.scene.entities.pop(); p },
            { let mut p = old.clone(); p.scene.entities[1].name = "Table".into(); p },
        ];
        assert!(more.iter().all(|next| obstacle(&old, next, false).is_some()));
        assert_eq!(obstacle(&old, &set("rock", &|c| c.transform.translation[0] = 4.), false), None, "it stayed");
        // How coarse rays see a model depends on its scale, not on its place.
        assert_eq!(obstacle(&old, &set("desk", &|c| c.transform.translation[0] = 9.), true), None);
        assert!(obstacle(&old, &set("crate", &|c| c.transform.scale[0] = 9.), true).is_some());
        assert!(obstacle(&old, &set("lamp", &|c| c.visual.as_mut().unwrap().parts[0].scale[0] = 9.), true).is_some());

        // Another page around the game, or a build without its digests.
        let mut other = base.clone();
        other["entry"]["sha256"] = json!("0".repeat(64));
        assert!(parts.with_world(&other, &old, b"{}").unwrap().is_none());
        assert!(Parts::read(&folder.0).unwrap().is_none());
    }
}
