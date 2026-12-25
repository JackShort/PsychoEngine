//! Public level authoring, dependency inspection and portable render packages.
use crate::{
    error::{Args, id, page},
    project,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{borrow::Cow, collections::BTreeMap, fs, path::Path};
use world::{
    Project,
    levels::{self, Layout},
};

mod cells;
mod stream;

pub const GUIDE: &str = "Use level.configure with value {version:1,initial:'shore',shared:['camera','hero'],references:['hero','gate'],scenes:{shore:{},vault:{tags:['vault']}}}. Unassigned roots belong to the opening level. Children follow their root. Use level.inspect and level.members. In step(f), read f.level.id, f.level.pending and f.level.refs.gate.status. Return {level:{to:'vault',carry:{entities:['hero'],state:['key']}}} once the script unlocks entry. Sending the active ID restarts that level. SDK behavior c.request('travel',{type:'transition',value:{to:'shore'}}) needs write Level. For large worlds add cells:{size:64,origins:{shore:[0,0,0],vault:[1,0,0]},focus:'hero',prefetch:{},terrain:{segments:32},visibility:{tags:['landmark']}} and optional distant tracks. To keep elevated decks or walls collidable before handoff, select immutable static Body roots with cells.collision {tags:['bridge'],margin:3,limit:64}. Check collisionWindow in each level.inspect scene and f.level.refs.gate.collision independently of handle status. Use level.inspect with id and segment:{from:[0,1,0],to:[80,1,0]} to trace a route through the grid. Inspect level.members addresses and f.level.distant. See docs/levels.md, docs/cells.md and docs/cell-collision.md.";

pub fn example(op: &str, a: &mut Value) {
    if matches!(op, "level.set" | "level.remove" | "level.members") {
        a["id"] = json!("vault")
    }
    if op == "level.configure" {
        a["value"] = json!({"version":1,"initial":"shore","shared":["camera"],"leadTicks":2,
            "scenes":{"shore":{},"vault":{"tags":["vault"],"state":{"depth":1}}}});
    }
    if op == "level.set" {
        a["value"] = json!({"tags":["vault"],"state":{"depth":2},"terrain":{"elevation":1}});
    }
}
pub fn edit(p: &mut Project, op: &str, a: &Value) -> Result<Value> {
    let play = p
        .game
        .play
        .as_mut()
        .context("set game.play before configuring levels")?;
    if op == "level.clear" {
        let levels = play.levels.take().context("no levels configured")?;
        return Ok(json!({"op":op,"removed":levels.scenes.len()}));
    }
    if op == "level.configure" {
        play.levels = Some(
            serde_json::from_value(a["value"].clone()).context("invalid level configuration")?,
        );
    } else {
        let name = id(a.text("id")?)?;
        let config = play.levels.as_mut().context("set level.configure first")?;
        match op {
            "level.set" => {
                config.scenes.insert(
                    name.into(),
                    serde_json::from_value(a["value"].clone())
                        .context("invalid level definition")?,
                );
            }
            "level.remove" => {
                ensure!(config.scenes.remove(name).is_some(), "unknown level {name}")
            }
            _ => bail!("unknown level operation {op}"),
        }
    }
    let c = play.levels.as_ref().context("missing levels")?;
    Ok(
        json!({"op":op,"initial":c.initial,"scenes":c.scenes.keys().collect::<Vec<_>>(),"shared":c.shared.len()}),
    )
}
/// Author-side scene queries use the same partition as runtime navigation.
pub fn scope<'a>(p: &'a Project, a: &Value) -> Result<Cow<'a, Project>> {
    if let Some(c) = levels::config(p) {
        let active =
            levels::project(p, a.opt("level").unwrap_or(&c.initial)).map_err(anyhow::Error::msg)?;
        Ok(Cow::Owned(active))
    } else {
        ensure!(a.opt("level").is_none(), "no levels configured");
        Ok(Cow::Borrowed(p))
    }
}
pub fn inspect(p: &Project, rev: &str, op: &str, a: &Value) -> Result<Value> {
    let Some(c) = levels::config(p) else {
        ensure!(
            op == "level.inspect" && a.opt("id").is_none() && a.get("segment").is_none(),
            "no levels configured"
        );
        return Ok(json!({"revision":rev,"enabled":false,"scenes":[]}));
    };
    if levels::stream::enabled(p) {
        return stream::inspect(p, c, rev, op, a);
    }
    let layout = Layout::new(p, c).map_err(anyhow::Error::msg)?;
    if op == "level.members" {
        let name = a.text("id")?;
        ensure!(c.scenes.contains_key(name), "unknown level {name}");
        let rows=p.scene.entities.iter().filter(|e|layout.includes(&e.id,name)).map(|e|{
            let c=&e.components;
            json!({"id":e.id,"name":e.name,"parent":e.parent,"tags":e.tags,"owner":layout.owners[&e.id],
                "shared":layout.owners[&e.id].is_none(),"actor":c.driver.is_some()||c.body.is_some(),
                "body":c.body.as_ref().map(|b|b.kind),"navigation":c.collider.is_some(),
                "camera":c.camera.is_some(),"light":c.light.is_some(),"visual":c.prop.is_some()||c.visual.is_some()})
        }).collect();
        let mut out = page(rows, &format!("{rev}:level:{name}"), a)?;
        out["revision"] = json!(rev);
        out["id"] = json!(name);
        cells::members(p,c,&layout,name,&mut out)?;
        return Ok(out);
    }
    let segment:Option<levels::window::Segment>=a.get("segment").cloned().map(serde_json::from_value).transpose().context("expected segment {from:[x,y,z],to:[x,y,z]}")?;
    ensure!(segment.is_none()||a.opt("id").is_some(),"choose id to trace a segment in one cell frame");
    let mut scenes = vec![];
    for name in c
        .scenes
        .keys()
        .filter(|id| a.opt("id").is_none_or(|v| v == id.as_str()))
    {
        let mut active = layout.project(p, c, name).map_err(anyhow::Error::msg)?;
        let count=active.scene.entities.len();
        let standins=layout.append_scenery(p,c,&mut active).map_err(anyhow::Error::msg)?;
        let entities = &active.scene.entities[..count];
        let camera = entities
            .iter()
            .find(|e| e.components.camera.is_some())
            .map(|e| &e.id);
        let assets = active
            .assets
            .keys()
            .filter(|id| !crate::assets::users(&active, id).is_empty())
            .collect::<Vec<_>>();
        scenes.push(json!({"id":name,"opening":name==&c.initial,"entities":entities.len(),
            "roots":entities.iter().filter(|e|e.parent.is_none()).count(),"camera":camera,
            "terrain":active.game.terrain().form,"assets":assets,"scripts":active.scripts.keys().collect::<Vec<_>>(),
            "actors":entities.iter().filter(|e|e.components.driver.is_some()||e.components.body.is_some()).count(),
            "bodies":entities.iter().filter(|e|e.components.body.is_some()).count(),
            "colliders":entities.iter().filter(|e|e.components.collider.is_some()).count(),
            "lights":entities.iter().filter(|e|e.components.light.is_some()).count(),
            "folder":prefix(c,name)}));
        let row=scenes.last_mut().unwrap();
        if c.cells.as_ref().is_some_and(|g|g.visibility.is_some()){row["standins"]=json!(standins);}
        if let Some(segment)=segment{row["segment"]=json!(layout.trace(c,&active,segment).map_err(anyhow::Error::msg)?);}
        cells::inspect(p,&active,c,&layout,name,row)?;
    }
    ensure!(!scenes.is_empty(), "unknown level");
    let mut out = json!({"revision":rev,"enabled":true,"initial":c.initial,"version":c.version,
        "leadTicks":c.lead_ticks,"cancelInput":c.cancel_input,
        "scenes":scenes,"references":c.references,"shared":c.shared});
    if let Some(grid)=&c.cells {
        out["cells"]=json!({"size":grid.size,"focus":grid.focus,"rates":grid.rates,"prefetch":grid.prefetch,"tracks":grid.tracks});
        if let Some(terrain)=grid.terrain{out["cells"]["terrain"]=json!(terrain)}
        if let Some(spec)=&grid.visibility{out["cells"]["visibility"]=json!(spec)}
        if let Some(spec)=&grid.collision{out["cells"]["collision"]=json!(spec)}
    }
    if a.flag("source") {
        out["source"] = json!(c)
    }
    Ok(out)
}

/// Opaque folders keep case-distinct level IDs separate on every filesystem.
pub fn prefix(c: &levels::Config, name: &str) -> String {
    // Named visits in a streamed world share a single exported shell.
    if c.initial == name || c.cells.as_ref().is_some_and(|g| g.stream.is_some()) {
        String::new()
    } else {
        format!("levels/{}/", &world::digest(name.as_bytes())[..20])
    }
}
fn catalog(c: &levels::Config) -> Value {
    let scenes = c
        .scenes
        .keys()
        .map(|name| (name.clone(), prefix(c, name)))
        .collect::<BTreeMap<_, _>>();
    json!({"version":1,"initial":c.initial,"scenes":scenes,"cancelInput":c.cancel_input})
}
/// Visit every scene that export cooks with its own models and texture slots.
/// A streamed world has one, the shell of shared actors.
pub fn each_scope(
    p: &Project,
    mut visit: impl FnMut(Option<&str>, &Project) -> Result<()>,
) -> Result<()> {
    let Some(c) = levels::config(p) else {
        return visit(None, p);
    };
    if levels::stream::enabled(p) {
        return visit(Some(&c.initial), &stream::shell(p, c)?);
    }
    let layout = Layout::new(p, c).map_err(anyhow::Error::msg)?;
    for name in c.scenes.keys() {
        let scene = layout.presentation(p, c, name).map_err(anyhow::Error::msg)?;
        visit(Some(name), &scene)?;
    }
    Ok(())
}
pub(super) fn cook(p: &Project, root: &Path, dir: &Path, kept: Option<&dyn project::Keep>) -> Result<()> {
    let Some(c) = levels::config(p) else {
        return project::cook_scope(p, None, root, dir, kept);
    };
    if levels::stream::enabled(p) {
        return stream::cook(p, c, root, dir, kept);
    }
    each_scope(p, |name, scene| {
        let name = name.context("missing level")?;
        project::cook_scope(scene, Some(name), root, &dir.join(prefix(c, name)), kept)
            .with_context(|| format!("cook level {name}"))
    })?;
    let mut index=catalog(c);
    cells::index(p,c,dir,false,None,&mut index)?;
    project::atomic(dir.join("levels.json"), serde_json::to_vec(&index)?)
}
pub(super) fn collect(
    p: &Project,
    dir: &Path,
    files: &mut BTreeMap<String, Vec<u8>>,
    take: &mut impl FnMut(&str) -> Result<Vec<u8>>,
) -> Result<()> {
    let Some(c) = levels::config(p) else {
        return Ok(());
    };
    let mut add = |key: String| -> Result<()> {
        let data = take(&key)?;
        ensure!(
            files.insert(key.clone(), data).is_none(),
            "duplicate level resource {key}"
        );
        Ok(())
    };
    add("levels.json".into())?;
    if levels::stream::enabled(p) {
        for key in stream::files(p)? {
            add(key)?;
        }
        return Ok(());
    }
    for name in c.scenes.keys().filter(|name| **name != c.initial) {
        let dir_name = prefix(c, name);
        let manifest = format!("{dir_name}scenery.json");
        let index: art::scene::Manifest = project::cooked(dir, &manifest)?;
        add(manifest)?;
        for item in ["world.sky", "background.sky"] {
            if dir.join(&dir_name).join(item).is_file() {
                add(format!("{dir_name}{item}"))?;
            }
        }
        if !index.materials.is_empty() {
            add(format!("{dir_name}materials/coarse.mat"))?;
            for layer in &index.materials {
                for file in layer.streamed_files() {
                    add(format!("{dir_name}{file}"))?;
                }
            }
        }
        for page in index.page_names() {
            add(format!("{dir_name}scenery/{page}.mesh"))?;
        }
    }
    Ok(())
}
fn verify_background(
    root: &Path, entries: &serde_json::Map<String, Value>, base: &str, width: u32,
) -> Result<()> {
    use art::backdrop::{DETAIL, HEADER, valid_dimensions};
    let file = format!("{base}background.sky");
    let Some(binding) = entries.get(&file) else {
        ensure!(width == 0, "missing optional image declared by {base}scenery.json");
        return Ok(());
    };
    let sky = format!("{base}world.sky");
    ensure!(
        entries.contains_key(&sky)
            && valid_dimensions(width as usize, (width / 2) as usize)
            && binding["startup"] == false,
        "expected deferred background paired with {sky}"
    );
    let packet = crate::pack::read_logical(root, &file, entries.get(&file))?;
    let base = crate::pack::read_logical(root, &sky, entries.get(&sky))?;
    ensure!(packet.starts_with(DETAIL)
        && packet.get(4..HEADER) == Some(blake3::hash(&base).as_bytes().as_slice()),
        "background image does not match {sky}");
    Ok(())
}

pub(super) fn verify(root: &Path, entries: &serde_json::Map<String, Value>) -> Result<()> {
    if !entries.contains_key("levels.json") {
        ensure!(
            !entries.keys().any(|k| k.starts_with("levels/") || k.starts_with("stream/")),
            "missing level index"
        );
        if entries.contains_key("world.sky") || entries.contains_key("background.sky") {
            #[derive(serde::Deserialize)]
            struct Sky {
                #[serde(default, rename = "backgroundWidth")]
                width: u32,
            }
            let entry: Sky = serde_json::from_slice(&crate::pack::read_logical(root,"scenery.json",entries.get("scenery.json"))?)?;
            verify_background(root, entries, "", entry.width)?;
        }
        return Ok(());
    }
    let p: Project = project::cooked_world(root)?;
    let c = levels::config(&p).context("level index has no world catalog")?;
    ensure!(
        entries["levels.json"]["startup"] == true && entries.contains_key("levels.mjs"),
        "level builds need the startup index and the player level loader"
    );
    if levels::stream::enabled(&p) {
        return stream::verify(root, entries, &p, c);
    }
    let layout = Layout::new(&p, c).map_err(anyhow::Error::msg)?;
    let actual: Value = serde_json::from_slice(&crate::pack::read_logical(root, "levels.json", entries.get("levels.json"))?)?;
    let mut expected=catalog(c);
    cells::index(&p,c,root,true,Some(entries),&mut expected)?;
    if let Some(shared)=expected["cells"]["shared"].as_object(){
        for list in shared.values(){
            for key in list.as_array().context("missing shared files")?{
                let key=key.as_str().context("invalid shared file")?;
                ensure!(entries.contains_key(key),"missing shared cell dependency {key}");
            }
        }
    }
    ensure!(
        actual == expected,
        "level index does not match world catalog"
    );
    for name in c.scenes.keys() {
        let base = prefix(c, name);
        let manifest = format!("{base}scenery.json");
        let index: art::scene::Manifest = serde_json::from_slice(&crate::pack::read_logical(root, &manifest, entries.get(&manifest))?)?;
        verify_background(root, entries, &base, index.background_width)?;
        let active = layout.presentation(&p, c, name).map_err(anyhow::Error::msg)?;
        ensure!(
            active
                .scene
                .entities
                .iter()
                .enumerate()
                .all(|(i, e)| index.labels.get(&(2000 + i as u32)) == Some(&e.id)),
            "level {name} scenery and entity labels disagree"
        );
        let mut required = vec![manifest, format!("{base}scenery/foundation.mesh")];
        for page in &index.pages {
            required.push(format!("{base}scenery/{}.mesh", page.name));
        }
        if !index.materials.is_empty() {
            required.push(format!("{base}materials/coarse.mat"));
            for layer in &index.materials {
                for file in layer.streamed_files() {
                    required.push(format!("{base}{file}"));
                }
            }
        }
        let env = c.scenes[name]
            .environment
            .as_ref()
            .unwrap_or(&p.game.environment);
        if env.sky.as_ref().is_some_and(|v| v.asset.is_some()) {
            required.push(format!("{base}world.sky"));
        }
        for key in required {
            let item = entries
                .get(&key)
                .with_context(|| format!("level {name} is missing {key}"))?;
            ensure!(
                base.is_empty() || item["startup"] == false,
                "inactive level {name} in startup budget"
            )
        }
    }
    Ok(())
}
