//! Streamed worlds: inspection, the paged catalogue and per-cell packages.
//! The exporter cooks one shell foundation (shared roots, no ground). Each
//! catalogue page covers 16 x 16 cells with far terrain and stand-ins. Each
//! cell package lists the cell's visuals and its navigation tile digest.
//! Authoritative content stays in world.json, so a late package changes
//! only what is drawn.
use super::*;
use std::sync::Arc;
use world::levels::stream::{self, Live, World, far};

pub(super) fn open(p: &Project) -> Result<Arc<World>> {
    Ok(Arc::new(World::new(Arc::new(p.clone())).map_err(anyhow::Error::msg)?))
}
fn file(c: world::levels::cells::Cell) -> String {
    format!("stream/cells/c{}_{}_{}.json", c[0], c[1], c[2])
}
fn pages(w: &World) -> Vec<([i32; 2], i32)> {
    let mut out = std::collections::BTreeSet::new();
    for i in 0..w.count() {
        let c = w.nth(i).unwrap();
        out.insert((far::page_of(c).0, c[1]));
    }
    out.into_iter().collect()
}
pub(super) fn catalog(w: &World, c: &levels::Config) -> Value {
    let s = &w.stream;
    let size = w.size();
    let pages = pages(w).into_iter().map(|(p, y)| far::page_name(p, y)).collect::<Vec<_>>();
    json!({"version":1,"initial":c.initial,"scenes":{c.initial.clone():""},"cancelInput":c.cancel_input,
        "stream":{"size":size,"segments":w.tiles.segments,"extent":s.extent,"initialCell":w.initial,"cells":w.count(),
            "named":w.grid.origins.len(),"page":far::PAGE,"farSamples":far::FAR_SAMPLES,"pages":pages,
            "load":s.load(size),"release":s.release(size),"far":s.far,"folder":"stream/"}})
}
/// Cook the shell, every catalogue page and every cell package.
pub(super) fn cook(p: &Project, c: &levels::Config, root: &Path, dir: &Path) -> Result<()> {
    let w = open(p)?;
    let shell = stream::region::shell(&w, &c.initial).map_err(anyhow::Error::msg)?;
    project::cook_scope(&shell, root, dir).context("cook streamed shell")?;
    fs::create_dir_all(dir.join("stream/pages"))?;
    fs::create_dir_all(dir.join("stream/cells"))?;
    for (page, y) in pages(&w) {
        let data = far::page(&w, page, y).map_err(anyhow::Error::msg)?;
        project::atomic(dir.join(format!("stream/pages/{}.json", far::page_name(page, y))), serde_json::to_vec(&data)?)?;
    }
    for i in 0..w.count() {
        let cell = w.nth(i).unwrap();
        let data = far::package(&w, cell).map_err(anyhow::Error::msg)?;
        project::atomic(dir.join(file(cell)), serde_json::to_vec(&data)?)?;
        w.trim(cell, 2);
    }
    project::atomic(dir.join("levels.json"), serde_json::to_vec(&catalog(&w, c))?)
}
/// Every streamed resource beside the shell, in catalogue order.
pub(super) fn files(p: &Project) -> Result<Vec<String>> {
    let w = open(p)?;
    let mut out = pages(&w).into_iter().map(|(p, y)| format!("stream/pages/{}.json", far::page_name(p, y))).collect::<Vec<_>>();
    out.extend((0..w.count()).map(|i| file(w.nth(i).unwrap())));
    Ok(out)
}
pub(super) fn verify(root: &Path, entries: &serde_json::Map<String, Value>, p: &Project, c: &levels::Config) -> Result<()> {
    let w = open(p)?;
    let actual: Value = serde_json::from_slice(&crate::pack::read_logical(root, "levels.json", entries.get("levels.json"))?)?;
    ensure!(actual == catalog(&w, c), "streamed level index does not match world catalog");
    for key in files(p)? {
        let item = entries.get(&key).with_context(|| format!("streamed world is missing {key}"))?;
        ensure!(item["startup"] == false, "streamed cell package {key} in startup budget");
    }
    for key in ["scenery.json", "scenery/foundation.mesh"] {
        ensure!(entries.contains_key(key), "streamed shell is missing {key}");
    }
    Ok(())
}

/// level.inspect and level.members for a streamed world.
pub(super) fn inspect(p: &Project, c: &levels::Config, rev: &str, op: &str, a: &Value) -> Result<Value> {
    let w = open(p)?;
    let size = w.size();
    let s = &w.stream;
    if let Some(name) = a.opt("id") {
        let cell = w.cell(name).with_context(|| format!("unknown cell {name}"))?;
        let content = w.content(cell).map_err(anyhow::Error::msg)?;
        if op == "level.members" {
            let rows = content.entities.iter().map(|e| {
                let k = &e.components;
                json!({"id":e.id,"parent":e.parent,"tags":e.tags,"owner":name,"stamped":stream::stamped_home(&e.id).is_some(),
                    "actor":k.driver.is_some()||k.body.is_some(),"body":k.body.as_ref().map(|b|b.kind),"visual":k.visual.is_some()})
            }).collect();
            let mut out = page(rows, &format!("{rev}:level:{name}"), a)?;
            out["revision"] = json!(rev);
            out["id"] = json!(name);
            out["cell"] = json!(cell);
            return Ok(out);
        }
        let (proxies, _) = far::proxies(&content);
        let mut row = json!({"revision":rev,"enabled":true,"stream":true,"id":name,"cell":cell,"named":w.grid.origins.contains_key(name),
            "entities":content.entities.len(),"roots":content.trees.len(),"actors":content.actors,
            "visuals":proxies.len()/far::STRIDE,"package":file(cell),"page":far::page_name(far::page_of(cell).0, cell[1])});
        if let Some(at) = a.get("at") {
            let at: [f32; 3] = serde_json::from_value(at.clone()).context("expected at:[x,y,z] in this cell's frame")?;
            row["live"] = opening(&w, cell, at)?;
        }
        return Ok(row);
    }
    ensure!(op == "level.inspect", "choose a cell id");
    let start = match a.opt("cursor") {
        Some(t) => t.rsplit_once(':').filter(|v| v.0 == rev).context("cursor_expired")?.1.parse::<u64>()?,
        None => 0,
    };
    let limit = a.int("limit", 25)?.clamp(1, 250) as u64;
    let total = w.count();
    let rows = (start..total.min(start + limit))
        .map(|i| {
            let cell = w.nth(i).unwrap();
            let content = w.content(cell).map_err(anyhow::Error::msg)?;
            Ok(json!({"name":content.name,"cell":cell,"entities":content.entities.len(),"actors":content.actors.len()}))
        })
        .collect::<Result<Vec<_>>>()?;
    let end = start + rows.len() as u64;
    let initial = w.initial;
    let focus = match &w.grid.focus {
        Some(id) => p.by_id(id).map(|e| e.components.transform.translation).unwrap_or_default(),
        None => [0.; 3],
    };
    Ok(json!({"revision":rev,"enabled":true,"stream":true,"initial":c.initial,"version":c.version,"size":size,
        "extent":s.extent,"cells":total,"named":w.grid.origins.len(),"shared":c.shared,"references":c.references,
        "stamps":s.stamps.iter().map(|v|json!({"id":v.id,"prefab":v.prefab,"count":v.count,"chance":v.chance})).collect::<Vec<_>>(),
        "load":s.load(size),"release":s.release(size),"recenter":s.recenter(),"budget":s.budget,"far":s.far,
        "opening":opening(&w, initial, focus)?,
        "catalog":{"rows":rows,"total":total,"truncated":end<total,"cursor":(end<total).then(||format!("{rev}:{end}"))}}))
}
/// The live set a focus at `at` (metres in `cell`'s frame) opens with.
fn opening(w: &World, cell: world::levels::cells::Cell, at: [f32; 3]) -> Result<Value> {
    let focus = world::levels::cells::Address::new(cell, at, w.size()).map_err(anyhow::Error::msg)?;
    let live = Live::open(w, cell, &[focus]);
    Ok(live.view(w, &[focus]))
}
