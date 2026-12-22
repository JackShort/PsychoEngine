use anyhow::{Context,Result,ensure,bail};
use serde::{Serialize,de::DeserializeOwned};
use serde_json::{json,Value};
use std::{fs,path::{Path,PathBuf},collections::BTreeMap};
use world::{Project,Run,Recording,Command,PLAYER_NONE,valid_id};

pub fn json_file<T:DeserializeOwned>(path:impl AsRef<Path>)->Result<T>{
    let path=path.as_ref();
    let bytes=fs::read(path).with_context(||format!("read {}",path.display()))?;
    ensure!(bytes.len()<32*1024*1024,"oversized input");
    serde_json::from_slice(&bytes).with_context(||format!("parse {}",path.display()))
}
// Large scene data belongs to the typed world, both on disk and in a build.
// Keep the small metadata limit on json_file and avoid buffering a second
// copy of all terrain and collision vertices when reading the world.
fn scene_data<T:DeserializeOwned>(path:&Path)->Result<T>{
    let file=fs::File::open(path).with_context(||format!("read {}",path.display()))?;
    serde_json::from_reader(std::io::BufReader::new(file))
        .with_context(||format!("parse {}",path.display()))
}
pub(crate) fn cooked_world<T:DeserializeOwned>(root:&Path)->Result<T>{
    let path=local(root,"world.json")?;
    ensure!(fs::symlink_metadata(&path)?.is_file(),"invalid world file");
    scene_data(&path)
}
pub fn atomic(path:impl AsRef<Path>,data:impl AsRef<[u8]>)->Result<()> {
    let path=path.as_ref();
    if let Some(parent)=path.parent(){fs::create_dir_all(parent)?;}
    static TEMP_ID:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(0);
    let tmp=path.with_extension(format!("tmp.{}.{}.{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos(),TEMP_ID.fetch_add(1,std::sync::atomic::Ordering::Relaxed)));
    let mut f=fs::OpenOptions::new().create_new(true).write(true).open(&tmp)?;
    use std::io::Write;
    f.write_all(data.as_ref())?;f.sync_all()?;drop(f);fs::rename(tmp,path)?;
    Ok(())
}
pub fn save_json(path:impl AsRef<Path>,data:&impl Serialize)->Result<()>{
    let mut text=serde_json::to_string_pretty(data)?;text.push('\n');atomic(path,text)
}
/// The real path of an existing file or folder. Windows answers with its extended
/// form, `\\?\C:\game`, which shells and many programs refuse. This gives the
/// ordinary spelling wherever it names the same file.
pub fn canonical(path:impl AsRef<Path>)->std::io::Result<PathBuf>{
    let full=path.as_ref().canonicalize()?;
    #[cfg(windows)]
    if let Some(plain)=full.to_str().and_then(|s|s.strip_prefix(r"\\?\"))
        && plain.as_bytes().get(1)==Some(&b':')
        && std::path::absolute(plain).is_ok_and(|p|p.as_os_str()==plain) {
        return Ok(plain.into())
    }
    Ok(full)
}
#[test]
fn canonical_paths_are_ordinary_and_name_the_same_folder(){
    let dir=std::env::temp_dir();
    let path=canonical(&dir).unwrap();
    assert!(path.is_absolute()&&!path.to_str().unwrap().starts_with(r"\\?\"));
    assert_eq!(path.canonicalize().unwrap(),dir.canonicalize().unwrap());
    assert_eq!(canonical(&path).unwrap(),path);
    assert!(canonical(dir.join("psychoengine-missing-folder")).is_err());
}
pub fn local(base:&Path,rel:&str)->Result<PathBuf>{
    let part=Path::new(rel);
    ensure!(!rel.is_empty()&&part.components().all(|p|matches!(p,std::path::Component::Normal(_))),"relative project path required");
    let root=canonical(base)?;
    let mut path=root.clone();
    for p in part.components(){
        path.push(p);
        if let Ok(m)=fs::symlink_metadata(&path){ensure!(!m.file_type().is_symlink(),"symbolic links cannot be project files")}
    }
    let mut probe=path.as_path();while !probe.exists(){probe=probe.parent().context("invalid path")?;}
    ensure!(canonical(probe)?.starts_with(root),"out of project path");
    Ok(path)
}
fn files<T>(base:&Path,name:&str,ext:&str,load:impl Fn(&Path)->Result<T>)->Result<BTreeMap<String,T>>{
    let dir=local(base,name)?;
    if !dir.is_dir(){return Ok(BTreeMap::new())}
    let mut map=BTreeMap::new();
    for entry in fs::read_dir(dir)?{
        let entry=entry?;
        let file=entry.file_name();
        let Some(id)=file.to_str().and_then(|s|s.strip_suffix(ext)) else{continue};
        ensure!(valid_id(id)&&entry.file_type()?.is_file(),"invalid project record {id}");
        map.insert(id.into(),load(&entry.path())?);
    }
    Ok(map)
}
pub fn read(base:&Path)->Result<Project>{
    let game:world::Game=json_file(local(base,"game.json")?)?;
    ensure!(valid_id(&game.scene),"invalid scene id");
    // Scene geometry has its own schema and budgets. Stream into the typed scene
    // so checkout can read back large worlds emitted by source::records.
    let path=local(base,&format!("scenes/{}.scene.json",game.scene))?;
    ensure!(fs::symlink_metadata(&path)?.is_file(),"invalid scene file");
    let scene=scene_data(&path)?;
    let p=Project{game,scene,
        ui:crate::source::ui(base)?,
        kits:files(base,"kits",".json",|p|json_file(p))?,
        scripts:files(base,"scripts",".psy",|p|Ok(fs::read_to_string(p)?))?,
        routes:files(base,"routes",".json",|p|json_file(p))?,
        documents:files(base,"documents",".json",|p|json_file(p))?,
        assets:files(base,"assets",".asset.json",|p|json_file(p))?,
    };
    Ok(p)
}
pub fn write(base:&Path,p:&Project)->Result<()>{
    fs::create_dir_all(base)?;
    ensure!(crate::source::inspect(base)?.is_empty(),"project directory already contains source files");
    for (k,v) in crate::source::records(p)?{atomic(local(base,&k)?,v)?;}
    Ok(())
}
pub fn compile(p:&Project)->Result<Vec<u8>>{
    crate::native_extensions::validate(p)?;
    crate::packages::validate_lock(&p.game.package_lock)?;
    crate::packages::cook::validate_documents(p)?;
    p.validate().map_err(anyhow::Error::msg)?;
    crate::kit::validate(p)?;
    let module=world::cook_rules(&crate::kit::program(p)?).map_err(anyhow::Error::msg)?;
    world::levels::preflight(p).map_err(anyhow::Error::msg)?;
    run(p,&module,p.game.seed,PLAYER_NONE)?;
    Ok(module)
}
pub fn run(p:&Project,code:&[u8],seed:u32,seat:u8)->Result<Run>{Run::new(p,code,seed,seat).map_err(anyhow::Error::msg)}
pub fn cook_core(p:&Project,dir:&Path)->Result<Value>{
    cook_for(p,&std::env::current_dir()?,dir)
}
pub(crate) fn cook_scope(p:&Project,root:&Path,dir:&Path)->Result<()>{
    let mut meshes=crate::assets::meshes(root,p)?;
    let mut visuals=crate::model::pipeline::for_project(root,p)?;
    crate::surfaces::leaf_clusters::apply(root,p,&mut meshes,&mut visuals.materials)?;
    let mut cooked=art::props::cook_with_surfaces(p,&meshes,visuals.models,
        Some(&|asset|crate::assets::bytes(root,asset).map_err(|e|e.to_string()))).map_err(anyhow::Error::msg)?;
    crate::surfaces::bake_with_models(root,p,&mut cooked.index,dir,visuals.materials)?;
    for asset in p.assets.values().filter(|asset|asset.format=="actor"){
        let data=crate::assets::bytes(root,asset)?;
        let outfit=art::ensemble::Outfit::decode(&data).map_err(anyhow::Error::msg)?;
        let kind=outfit.body.info.kind;
        ensure!(matches!(kind.as_str(),"human"|"horse")&&!cooked.index.actors.contains(&kind),"invalid or duplicate actor binding {kind}");
        ensure!(outfit.lod.iter().flat_map(|m|&m.verts).all(|v| v.finish[2]>=32&&cooked.index.materials.iter().any(|l|l.slot==u32::from(v.finish[2]-32))),"actor material is missing");
        atomic(dir.join(format!("actors/{kind}.act")),data)?;
        cooked.index.actors.push(kind);
    }
    for (meta,geom) in cooked.index.pages.iter().zip(&cooked.pages){
        atomic(dir.join(format!("scenery/{}.mesh",meta.name)),geom)?;
    }
    if let Some((sky,id))=p.game.environment.sky.as_ref().and_then(|s|s.asset.as_ref().map(|id|(s,id))){
        let source=crate::assets::bytes(root,&p.assets[id])?;
        let (base,background)=crate::radiance::package(&source,sky.filter)?;
        ensure!(background.is_some()==(p.assets[id].settings["backgroundWidth"]==4096),
            "sky background settings differ from the prepared source");
        atomic(dir.join("world.sky"),base)?;
        if let Some(bytes)=background{
            cooked.index.background_width=art::backdrop::WIDTH as u32;
            atomic(dir.join("background.sky"),bytes)?;
        }
    }
    atomic(dir.join("scenery.json"),serde_json::to_vec(&cooked.index)?)?;
    Ok(())
}
/// Cloth and hair settings that the player reads while the game runs. An import
/// stores the author's settings directly and a prepared model stores them as its
/// recipe, so look in both. The player finds them at the top level.
fn live_simulation(settings:&Value)->Vec<(&'static str,Value)>{
    ["liveCloth","cloth","liveGroom","groomSim"].into_iter().filter_map(|key|{
        let value=[Some(settings),settings.get("recipe")].into_iter().flatten().find_map(|v|v.get(key))?;
        (value.is_boolean()||value.is_object()).then(||(key,value.clone()))
    }).collect()
}
pub(crate) fn strip_world(p:&Project,root:&Path)->Result<Project>{
    let mut c=p.clone();
    crate::plugin::global_author_registry().cook_project(root,&mut c)?;
    c.game.native_extensions.clear();
    // A streamed world stamps its cells from prefabs while it runs.
    let stamped=p.game.play.as_ref().and_then(|v|v.levels.as_ref()?.cells.as_ref()?.stream.as_ref()).map(|s|s.stamps.iter().map(|v|v.prefab.clone()).collect::<Vec<_>>()).unwrap_or_default();
    c.scene.recipes.clear();c.scene.instances.clear();c.scene.prefabs.retain(|k,_|stamped.contains(k));
    c.ui=Value::Null;
    c.routes.clear();c.documents.clear(); c.scripts.clear();c.scripts.insert(c.game.rules.clone(),String::new());
    if let Some(sdk)=c.game.play.as_ref().and_then(|v|v.sdk.as_ref()){
        for b in sdk.behaviors.values(){c.scripts.insert(b.script.clone(),String::new());}
        for key in sdk.libraries.values(){c.scripts.insert(key.clone(),String::new());}
    }
    for (name,kit) in &mut c.kits{
        *kit=if name=="battle.companies"{json!({"parameters":p.battle_settings().map_err(anyhow::Error::msg)?})}else{Value::Null}
    }
    c.assets.retain(|k,_|!crate::assets::users(p,k).is_empty());
    let poses=world::plugins::simulation::bones::required(p);
    for asset in c.assets.values_mut(){
        let binding=crate::plugins::animation::retain(root,asset,poses)?;
        let live=live_simulation(&asset.settings);
        asset.source.clear();asset.settings=if asset.format=="wav"{
            let mut meta=serde_json::json!({"cue":asset.settings["cue"],"caption":asset.settings["caption"]});
            // Tracked voices reconstruct source frames and rate in the player.
            for kind in ["pcm","stream"]{
                if let Some(info)=asset.settings.get(kind){meta[kind]=info.clone()}
            }
            meta
        }else if poses && asset.format=="actor"{serde_json::json!({"actor":asset.settings["actor"]})}
        // The player builds its light profile texture from the raster.
        else if asset.format=="profile"{serde_json::json!({"profile":asset.settings["profile"]})}
        else if let Some(m)=asset.settings.get("motion"){serde_json::json!({"motion":m})}else{Value::Null};
        if let Some(data)=binding{asset.settings[world::plugins::simulation::bones::asset::FIELD]=data;}
        for(key,value) in live{asset.settings[key]=value;}
    }
    Ok(c)
}
pub fn cook_for(p:&Project,root:&Path,dir:&Path)->Result<Value>{
    crate::native_extensions::web(p)?;
    let bytes=compile(p)?;
    crate::assets::check_rights(p)?;
    crate::levels::cook(p,root,dir)?;
    let c=strip_world(p,root)?;
    atomic(dir.join("world.json"),serde_json::to_vec(&c)?)?;
    atomic(dir.join("orders.psbc"),&bytes)?;
    Ok(json!({"world":world::fingerprint(&c),"module":world::digest(&bytes),"counts":p.counts()}))
}
pub fn play(p:&Project,code:&[u8],route:&Value)->Result<Value>{
    let seat=route["seat"].as_u64().unwrap_or(255).try_into()?;
    let seed=route["seed"].as_u64().unwrap_or(p.game.seed as u64).try_into()?;
    let mut run=run(p,code,seed,seat)?;
    if let Some(inputs)=route["commands"].as_array(){
        for v in inputs{
            let command:Command=serde_json::from_value(v.clone())?;
            run.enqueue(command).map_err(anyhow::Error::msg)?;
        }
    }
    if !route["recording"].is_null(){
        let r:Recording=serde_json::from_value(route["recording"].clone())?;
        run.restore(&r).map_err(anyhow::Error::msg)?;
    }else{
        run.advance(route["ticks"].as_u64().unwrap_or(p.game.tick_limit as u64).try_into()?).map_err(anyhow::Error::msg)?;
    }
    let mut checks=vec![];
    if let Some(fields)=route["expect"].as_object(){
        for(k,expected) in fields{
            let value=match k.as_str(){
              "ends"=>json!(run.state.result.is_some()),
              "winner"=>json!(run.state.result.as_ref().and_then(|r|r.winner)),
              "reason"=>json!(run.receipts.last().map(|r|&r.reason)),
              "accepted"=>json!(run.receipts.last().map(|r|r.accepted)),
              "atLeastPairs"=>json!(run.state.encounters.count_ones()),
              "uniqueMembers"=>json!(run.state.units.len()),
              "objective"=>json!(run.state.result.as_ref().map(|r|&r.reason)),
              "completed"=>json!(run.state.walker.as_ref().map(|w|&w.completed)),
              "inventory"=>json!(run.state.walker.as_ref().map(|w|&w.inventory)),
              "digest"=>json!(run.state.digest()),
              "eventCount"=>json!(run.events.len()),
              "level"=>json!(run.active_level().map(|v|&v.id)),
              k if k.starts_with("level/")=>run.level_view().and_then(|v|v.pointer(&k[5..]).cloned()).with_context(||format!("missing level assertion {k}"))?,
              "state"=>json!(run.state.play.as_ref().map(|g|&g.state)),
              k if k.starts_with("state/")||k.starts_with("ui/")=>{
                 let play=run.state.play.as_ref().context("state assertions need a scripted game")?;
                 let (base,field)=if k.starts_with("ui/"){(&play.ui,&k[2..])}else{(&play.state,&k[5..])};
                 base.pointer(field).cloned().with_context(||format!("assertion references missing field {k}"))?
              }
              k if k.starts_with("events/")=>json!(run.events.iter().filter(|e|e.kind==&k[7..]).count()),
              _=>bail!("unknown assertion {k}")
            };
            let pass=if k=="atLeastPairs"{value.as_u64()>=expected.as_u64()}else{&value==expected};
            checks.push(json!({"assert":k,"expected":expected,"observed":value,"pass":pass}))
        }
    }
    run.state.invariant().map_err(anyhow::Error::msg)?;
    Ok(json!({"route":route["id"],"runner":"native","verdict":if checks.iter().all(|c|c["pass"]==true){"pass"}else{"fail"},
        "checks":checks,"recording":run.recording(),"status":run.inspect(),"receipts":run.receipts}))
}

pub fn validate(p:&Project)->Result<()>{
    crate::assets::validate(p)?;
    if !p.ui.is_null(){crate::ui::validate(p)?;}
    let _=crate::source::records(p)?;
    let mut plugin_issues=Vec::new();
    crate::plugin::global_author_registry().validate_project(p,&mut plugin_issues);
    if !plugin_issues.is_empty(){
        return crate::error::fault("validation_failed","Fix the plugin configuration and retry",json!({"issues":plugin_issues}))
    }
    if p.game.play.is_none()&&p.game.armies.is_empty()&&p.counts().players==0{
        crate::native_extensions::validate(p)?;
        crate::packages::cook::validate_documents(p)?;
        p.validate().map_err(anyhow::Error::msg)?;
        crate::kit::validate(p)?;
        world::cook_rules(&crate::kit::program(p)?).map_err(anyhow::Error::msg)?;
    }else{compile(p)?;}
    Ok(())
}
pub fn template(name:&str)->Result<Project>{
    if name=="blank"{
        let mut p:Project=serde_json::from_value(json!({
            "game":{"schema":world::ENGINE_API,"id":"blank","name":"Untitled","scene":"main","seed":1,
                "tickLimit":world::MAX_TICKS,"armies":[],"rules":"game",
                "play":{"sdk":{"version":1},"state":{},"controls":{"move":false}},"environment":{"vegetation":0.0},"terrain":{}},
            "scene":{"schema":world::ENGINE_API,"scene":"main","entities":[
                {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,8,16]},"Camera":{"target":[0,1,0],"fov":52}}}
            ]}
        }))?;
        p.scripts.insert("game".into(),include_str!("../../../examples/programs/default.psy").into());
        p.ui=json!({"version":1,"fonts":{"numbers":"builtin:mono"},"initial":{"saved":false},
            "hotKeys":{"Escape":"back","Back":"back"},
            "jsx":concat!(include_str!("../../../examples/programs/lib/play.jsx"),"\n",include_str!("../../../examples/programs/default.jsx")),
            "css":include_str!("../../../examples/programs/lib/play.css")});
        validate(&p)?;
        return Ok(p)
    }
    let mut p=world::fixtures::example();
    match name{
        "four-banners"=>{},
        "duel"=>{
            p.game.id="duel".into();p.game.name="The Meeting".into();p.game.armies.truncate(2);
            p.game.description="A meeting in the meadow".into();
            p.scene.entities.retain(|e|matches!(e.id.as_str(),"oak_watch"|"sun_watch")||e.components.camera.is_some());
            for e in &mut p.scene.entities{
                if let Some(f)=e.components.formation.as_mut(){
                    let z=if f.owner=="oak"{1}else{-1};
                    e.components.transform=world::Transform::at(0.,0.,z as f32*15.);
                    f.facing=[0,-z];
                }
            }
            p.routes.clear();
            p.routes.insert("meeting".into(),json!({"id":"meeting","seat":255,"ticks":36000,"expect":{"ends":true,"uniqueMembers":24}}));
            p.kits.get_mut("battle.companies").unwrap()["fixtures"]=json!(["meeting"]);
        }
        _=>bail!("templates are blank, duel and four-banners")
    }
    // Expand project-authored JSX and styles into editable project files.
    // A template has no rights to the reference game's acquired asset files.
    let mut ui:Value=serde_json::from_str(include_str!("../../../examples/programs/four-banners.ui/config.json"))?;
    ui["jsx"]=Value::String(concat!(include_str!("../../../examples/programs/lib/play.jsx"),"\n",
        include_str!("../../../examples/programs/four-banners.ui/game.jsx")).into());
    ui["css"]=Value::String(concat!(include_str!("../../../examples/programs/lib/play.css"),"\n",
        include_str!("../../../examples/programs/four-banners.ui/game.css")).into());
    ui["fonts"]=json!({"numbers":"builtin:mono"});
    ui["images"]=json!({});
    ui["presentation"]["audio"]=json!({"cues":{"choose":{"preset":"beep","bus":"ui"},"confirm":{"preset":"ping","bus":"ui"}}});
    if name=="duel"{
        ui["initial"]=json!({"saved":false});
        ui["presentation"].as_object_mut().unwrap().remove("workload");
    }
    p.ui=ui;
    validate(&p)?;
    Ok(p)
}
#[cfg(test)]
mod template_tests {
    use super::*;
    #[test]
    fn starting_projects_do_not_depend_on_another_projects_asset_grants() -> Result<()> {
        for id in ["blank", "duel", "four-banners"] {
            let p=template(id)?;
            assert!(p.assets.is_empty());
            assert!(p.ui["fonts"].as_object().unwrap().values().all(|v|v=="builtin:mono"));
            assert!(p.ui["images"].as_object().is_none_or(|m|m.is_empty()));
            assert!(crate::audio::file_users(&p,"score").is_empty());
            assert!(!crate::ui::cook(&p,Path::new("."))?.is_empty());
        }
        Ok(())
    }
}
