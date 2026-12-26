//! Public spatial addresses and a cell-to-file index. Physics, rules and
//! navigation source stay available in the startup world. Only the prepared
//! visual package participates in directional prefetch.
use super::*;
use world::levels::cells::{Address, Grid};

fn local_tracks(layout: &Layout, grid: &Grid, id: &str) -> Vec<String> {
    grid.tracks
        .iter()
        .filter(|(_, t)| layout.owners[&t.entity].as_deref() == Some(id))
        .map(|(k, _)| k.clone())
        .collect()
}

pub(super) fn members(
    p: &Project,
    c: &levels::Config,
    layout: &Layout,
    id: &str,
    out: &mut Value,
) -> Result<()> {
    let Some(grid) = &c.cells else { return Ok(()) };
    let origin = grid.origins[id];
    let active = layout.project(p, c, id).map_err(anyhow::Error::msg)?;
    out["origin"] = json!(origin);
    out["size"] = json!(grid.size);
    for row in out["rows"]
        .as_array_mut()
        .context("expected level members")?
    {
        let key = row["id"].as_str().context("missing member ID")?;
        let e = active.by_id(key).context("missing cell entity")?;
        let pos = art::scene::entity_matrix(&active, e)
            .w_axis
            .truncate()
            .to_array();
        let a = Address::new(origin, pos, grid.size).map_err(anyhow::Error::msg)?;
        let tracks = grid
            .tracks
            .iter()
            .filter(|(_, t)| t.entity == key)
            .map(|(id, _)| id)
            .collect::<Vec<_>>();
        row["address"] = json!(a);
        row["translation"] = json!(pos);
        row["tracks"] = json!(tracks);
    }
    Ok(())
}

fn sounds(p: &Project, sealed: bool) -> Vec<String> {
    let mut files = vec!["world.json".to_string()];
    for (name, asset) in &p.assets {
        if asset.format == "wav" && (sealed || !crate::assets::users(p, name).is_empty()) {
            files.push(format!("audio/{name}.wav"))
        }
    }
    files
}
pub(super) fn inspect(
    p: &Project,
    active: &Project,
    c: &levels::Config,
    layout: &Layout,
    name: &str,
    row: &mut Value,
) -> Result<()> {
    let Some(grid) = &c.cells else { return Ok(()) };
    let dir = prefix(c, name);
    let play = active.game.play.as_ref().context("cell needs game.play")?;
    let bodies = active
        .scene
        .entities
        .iter()
        .filter_map(|e| {
            let x = &e.components;
            (x.body.is_some() || x.collider.is_some()).then(|| {
                (
                    &e.id,
                    art::scene::entity_matrix(active, e).to_cols_array(),
                    &x.body,
                    &x.collider,
                )
            })
        })
        .collect::<Vec<_>>();
    let collision = world::fingerprint(&(active.game.terrain(), &play.physics, bodies));
    let collision=if grid.collision.is_some(){
        row["collisionWindow"]=play.cell_solids.report();
        world::fingerprint(&(collision,&row["collisionWindow"]["revision"]))
    }else{collision};
    let navigation = world::fingerprint(&(&collision, &play.navigation));
    let terrain = world::fingerprint(&active.game.terrain());
    let entities = &active.scene.entities;
    let placement = entities
        .iter()
        .map(|e| {
            let x = &e.components;
            (
                &e.id,
                &e.parent,
                &x.transform,
                &x.prop,
                &x.visual,
                &x.camera,
                &x.light,
                &x.emitter,
            )
        })
        .collect::<Vec<_>>();
    let actors = entities
        .iter()
        .filter_map(|e| {
            let x = &e.components;
            x.driver.as_ref().map(|d| (&e.id, &x.transform, d))
        })
        .collect::<Vec<_>>();
    let mut sound_assets = BTreeMap::new();
    let mut images = BTreeMap::new();
    for id in row["assets"].as_array().context("cell asset list")? {
        let key = id.as_str().context("invalid asset ID")?;
        let a = &p.assets[key];
        if a.format == "wav" {
            sound_assets.insert(key, &a.digest);
        } else {
            images.insert(key, (&a.digest, &a.settings));
        }
    }
    let audio = world::fingerprint(&(&play.audio, sound_assets));
    let mut visual = world::fingerprint(&(&terrain, &active.game.environment, placement, images));
    if let Some(patch)=&active.game.terrain().cell_patch{
        let n=patch.segments;
        let edge=n.min(16);
        let groups=9*(n/edge).pow(2);
        row["terrainWindow"]=json!(patch);
        row["terrainWindow"]["heightBytes"]=json!(patch.samples*2);
        row["terrainWindow"]["clusters"]=json!(groups);
        row["terrainWindow"]["triangles"]=json!(18*n*n);
        row["terrainWindow"]["vertices"]=json!(groups*(edge+1)*(edge+1));
        row["terrainWindow"]["halfExtent"]=json!(1.5*patch.size as f32);
        visual=world::fingerprint(&(visual,patch,patch.appearance()));
    }
    let state = world::fingerprint(&(
        &play.state,
        &play.sdk,
        &play.npc,
        &active.scripts,
        &play.controls,
        &active.game.plugin_configs,
        actors,
        grid,
    ));
    row["origin"] = json!(grid.origins[name]);
    row["neighbors"] = json!(grid.neighbors(name));
    row["tracks"] = json!(local_tracks(layout, grid, name));
    row["dependencies"] = json!({
        "visual":{"sourceDigest":visual,"index":format!("{dir}scenery.json"),"foundation":format!("{dir}scenery/foundation.mesh")},
        "terrain":{"files":["world.json"],"sourceDigest":terrain},
        "collision":{"files":["world.json"],"sourceDigest":collision},
        "navigation":{"files":["world.json"],"sourceDigest":navigation,"configured":play.navigation.is_some()},
        "audio":{"files":sounds(p,false),"sourceDigest":audio},
        "gameplay":{"files":["world.json","orders.psbc"],"sourceDigest":state}
    });
    Ok(())
}

pub(super) fn index(
    p: &Project,
    c: &levels::Config,
    root: &Path,
    sealed: bool,
    entries: Option<&serde_json::Map<String, Value>>,
    manifest: &mut Value,
) -> Result<()> {
    let Some(grid) = &c.cells else { return Ok(()) };
    let layout = Layout::new(p, c).map_err(anyhow::Error::msg)?;
    let mut packages = BTreeMap::<&str, Value>::new();
    for name in c.scenes.keys() {
        let folder = prefix(c, name);
        let file = format!("{folder}scenery.json");
        let index: art::scene::Manifest = serde_json::from_slice(&crate::pack::read_logical(
            root,
            &file,
            entries.and_then(|map| map.get(&file)),
        )?)?;
        let resident = index.foundation().collect::<Vec<_>>();
        let mut foundation = vec![file];
        foundation.extend(resident.iter().map(|page| format!("{folder}scenery/{page}.mesh")));
        let mut detail = vec![];
        for page in index.page_names() {
            if !resident.contains(&page) {
                detail.push(format!("{folder}scenery/{page}.mesh"));
            }
        }
        if !index.materials.is_empty() {
            foundation.push(format!("{folder}materials/coarse.mat"));
            for layer in &index.materials {
                for file in layer.streamed_files() {
                    detail.push(format!("{folder}{file}"))
                }
            }
        }
        let env = c.scenes[name]
            .environment
            .as_ref()
            .unwrap_or(&p.game.environment);
        if env.sky.as_ref().is_some_and(|sky| sky.asset.is_some()) {
            foundation.push(format!("{folder}world.sky"));
            if index.background_width > 0 {
                detail.push(format!("{folder}background.sky"));
            }
        }
        let mut bytes = 0u64;
        for path in &foundation {
            bytes += match entries.and_then(|map| map.get(path)) {
                Some(entry) if entry["brotli"]["only"] == 1 => {
                    entry["bytes"].as_u64().context("missing foundation bytes")?
                }
                _ => fs::metadata(project::local(root, path)?)?.len(),
            };
        }
        packages.insert(name,json!({"origin":grid.origins[name],"neighbors":grid.neighbors(name),
            "foundation":foundation,"foundationBytes":bytes,"detail":detail,"tracks":local_tracks(&layout,grid,name)}));
    }
    manifest["cells"] = json!({
        "size":grid.size,"maxBytes":grid.prefetch.map_or(0,|h|h.max_bytes),"packages":packages,
        "shared":{"terrain":["world.json"],"collision":["world.json"],"navigation":["world.json"],
            "audio":sounds(p,sealed),"gameplay":["world.json","orders.psbc"]}
    });
    Ok(())
}
