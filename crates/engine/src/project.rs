use anyhow::{Context,Result,ensure,bail};
use serde::{Serialize,de::DeserializeOwned};
use serde_json::{json,Value};
use std::{fs,path::{Path,PathBuf},collections::BTreeMap};
use world::{Project,Run,Recording,Command,PLAYER_NONE,valid_id};

/// Read a file, or say which one could not be read. Windows and Unix both leave
/// the name out of their own message.
pub fn load(path:&Path)->Result<Vec<u8>>{fs::read(path).map_err(|e|unread(path,&e))}
pub fn load_text(path:&Path)->Result<String>{fs::read_to_string(path).map_err(|e|unread(path,&e))}
/// What a path names, without following a link.
pub fn inspect(path:&Path)->Result<fs::Metadata>{fs::symlink_metadata(path).map_err(|e|unread(path,&e))}
/// One message, because some callers keep only the outermost.
fn unread(path:&Path,reason:&std::io::Error)->anyhow::Error{anyhow::anyhow!("read {}: {reason}",path.display())}
pub fn json_file<T:DeserializeOwned>(path:impl AsRef<Path>)->Result<T>{
    let path=path.as_ref();
    let file=fs::File::open(path).map_err(|e|unread(path,&e))?;
    serde_json::from_reader(std::io::BufReader::new(file))
        .with_context(||format!("parse {}",path.display()))
}
// Stream large typed scenes directly from disk so we never double-buffer
// vertex and instance arrays.
fn scene_data<T:DeserializeOwned>(path:&Path)->Result<T>{
    json_file(path)
}
pub fn cooked_world<T:DeserializeOwned>(root:&Path)->Result<T>{cooked(root,"world.json")}
/// A cooked file that grows with what a level places, such as `scenery.json`.
pub fn cooked<T:DeserializeOwned>(root:&Path,name:&str)->Result<T>{
    let path=local(root,name)?;
    ensure!(inspect(&path)?.is_file(),"invalid cooked file {name}");
    scene_data(&path)
}
pub fn atomic(path:impl AsRef<Path>,data:impl AsRef<[u8]>)->Result<()> {
    let path=path.as_ref();
    let tmp=beside(path)?;
    let mut f=fs::OpenOptions::new().create_new(true).write(true).open(&tmp)?;
    use std::io::Write;
    f.write_all(data.as_ref())?;f.sync_all()?;drop(f);fs::rename(tmp,path)?;
    Ok(())
}
/// An unused name in the folder of `path`, which is made if it doesn't exist.
pub(crate) fn beside(path:&Path)->Result<PathBuf>{
    if let Some(parent)=path.parent(){fs::create_dir_all(parent)?;}
    static TEMP_ID:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(0);
    Ok(path.with_extension(format!("tmp.{}.{}.{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos(),TEMP_ID.fetch_add(1,std::sync::atomic::Ordering::Relaxed))))
}
/// Like `atomic`, for bytes that the file `from` already holds. APFS, Btrfs and
/// XFS let the copy share its blocks, so it takes no room until one of the two
/// changes. False when that didn't work out, and then nothing is written.
pub(crate) fn twin(from:&Path,path:&Path,data:&[u8])->Result<bool>{
    let tmp=beside(path)?;
    let copied=fs::copy(from,&tmp).is_ok_and(|n|n==data.len() as u64)
        &&fs::read(&tmp).is_ok_and(|b|b==data)
        // Windows writes a file out only for somebody who may change it.
        &&fs::OpenOptions::new().read(true).write(cfg!(windows)).open(&tmp).and_then(|f|f.sync_all()).is_ok()
        &&fs::rename(&tmp,path).is_ok();
    if !copied{let _=fs::remove_file(&tmp);}
    Ok(copied)
}
/// Write the generated files of a folder that is still being made, see `put`.
/// `atomic` waits for the drive once per file, which took minutes for a level
/// with twenty thousand detail pages.
pub(crate) fn fresh<B:AsRef<[u8]>+Sync>(files:&[(PathBuf,B)])->Result<()>{
    let folders=files.iter().filter_map(|(path,_)|path.parent()).collect::<std::collections::BTreeSet<_>>();
    for folder in folders{fs::create_dir_all(folder)?;}
    crate::pack::each(files,|(path,data)|put(path,data))?;
    files.last().map_or(Ok(()),|(path,_)|settle(path))
}
/// Write one of many files that nothing reads before all are there. It gets its
/// name at once. One call of `settle` after the last file makes them all last.
/// The folder exists.
pub(crate) fn put(path:&Path,data:impl AsRef<[u8]>)->Result<()>{
    use std::io::Write;
    let mut f=match fs::OpenOptions::new().create_new(true).write(true).open(path){
        Ok(f)=>f,
        Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>return atomic(path,data),
        Err(e)=>return Err(e).with_context(||format!("write {}",path.display())),
    };
    f.write_all(data.as_ref())?;
    hand_over(&f)
}
/// Hand a file to the drive. On a Mac `sync_all` would also empty the drive's
/// own cache, which is needed only once for many files, in `settle`.
pub(crate) fn hand_over(f:&fs::File)->Result<()>{
    #[cfg(target_os="macos")]
    {
        use std::os::fd::AsRawFd;
        ensure!(unsafe{libc::fsync(f.as_raw_fd())}==0,std::io::Error::last_os_error());
    }
    #[cfg(not(target_os="macos"))]
    f.sync_all()?;
    Ok(())
}
/// Wait until the drive has all that `hand_over` gave it. `path` is one of the files.
pub(crate) fn settle(path:&Path)->Result<()>{
    #[cfg(target_os="macos")]
    fs::File::open(path)?.sync_all()?;
    #[cfg(not(target_os="macos"))]
    let _=path;
    Ok(())
}
/// Whether a folder has all these files with these sizes. The list of a folder
/// names the sizes. Asking for each file alone takes ten times as long on Windows.
pub(crate) fn has_all<'a>(dir:&Path,files:impl IntoIterator<Item=(&'a str,u64)>)->bool{
    let mut lists=BTreeMap::<&str,std::collections::HashMap<std::ffi::OsString,u64>>::new();
    files.into_iter().all(|(name,bytes)|{
        let (folder,file)=name.rsplit_once('/').unwrap_or(("",name));
        let list=lists.entry(folder).or_insert_with(||fs::read_dir(dir.join(folder)).into_iter().flatten().flatten()
            .filter_map(|e|Some((e.file_name(),e.metadata().ok().filter(|m|m.is_file())?.len()))).collect());
        // The list of a file with several names can be behind.
        Path::new(name).components().all(|c|matches!(c,std::path::Component::Normal(_)))
            &&(list.get(std::ffi::OsStr::new(file))==Some(&bytes)
                ||fs::symlink_metadata(dir.join(name)).is_ok_and(|m|m.is_file()&&m.len()==bytes))
    })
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
/// The path of a file for a library that opens it by itself. Unlike Rust's own functions, SQLite
/// finds no file on Windows whose ordinary path has 260 characters or more, and it adds up to
/// eight for the files beside it.
pub fn for_library(file:PathBuf)->PathBuf{
    #[cfg(windows)]
    if file.as_os_str().len()>=250
        && let (Some(folder),Some(name))=(file.parent(),file.file_name())
        && let Ok(folder)=folder.canonicalize() {
        return folder.join(name)
    }
    file
}
#[test]
fn fresh_files_arrive_whole_and_replace_what_is_there()->Result<()>{
    let dir=std::env::temp_dir().join(format!("engine-fresh-{}",std::process::id()));
    fs::create_dir_all(dir.join("a"))?;
    fs::write(dir.join("a/3.bin"),b"an older and longer file")?;
    let files=(0..500u32).map(|i|(dir.join(format!("{}/{i}.bin",if i%2==0{"b/c"}else{"a"})),i.to_le_bytes().repeat(i as usize))).collect::<Vec<_>>();
    fresh(&files)?;
    for (path,data) in &files{assert_eq!(&fs::read(path)?,data,"{}",path.display());}
    assert_eq!(fs::read_dir(dir.join("a"))?.count(),250,"no temporary file is left");
    fresh::<Vec<u8>>(&[])?;
    fs::remove_dir_all(dir)?;
    Ok(())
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
#[cfg(test)]
#[test]
fn portable_paths_use_forward_slashes(){
    assert_eq!(portable(&Path::new("assets").join("textures").join("tile.png")).unwrap(),"assets/textures/tile.png");
    #[cfg(windows)]
    assert_eq!(portable(Path::new(r"assets\textures\tile.png")).unwrap(),"assets/textures/tile.png");
}
/// A relative path as projects and receipts store it, with `/` on every
/// system. Windows callers may pass `\`, which separates folders only there.
pub fn portable(rel:&Path)->Result<String>{
    let parts=rel.components().map(|c|c.as_os_str().to_str()).collect::<Option<Vec<_>>>().context("path is not UTF-8")?;
    Ok(parts.join("/"))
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
fn files_checked<T>(base:&Path,name:&str,ext:&str,valid:impl Fn(&str)->bool,load:impl Fn(&Path)->Result<T>)->Result<BTreeMap<String,T>>{
    let dir=local(base,name)?;
    if !dir.is_dir(){return Ok(BTreeMap::new())}
    let mut map=BTreeMap::new();
    for entry in fs::read_dir(dir)?{
        let entry=entry?;
        let file=entry.file_name();
        let Some(id)=file.to_str().and_then(|s|s.strip_suffix(ext)) else{continue};
        ensure!(valid(id)&&entry.file_type()?.is_file(),"invalid project record {id}");
        map.insert(id.into(),load(&entry.path())?);
    }
    Ok(map)
}
fn files<T>(base:&Path,name:&str,ext:&str,load:impl Fn(&Path)->Result<T>)->Result<BTreeMap<String,T>>{
    files_checked(base,name,ext,valid_id,load)
}
pub fn read(base:&Path)->Result<Project>{
    let game:world::Game=json_file(local(base,"game.json")?)?;
    ensure!(valid_id(&game.scene),"invalid scene id");
    // Scene geometry has its own schema and budgets. Stream into the typed scene
    // so checkout can read back large worlds emitted by source::records.
    let path=local(base,&format!("scenes/{}.scene.json",game.scene))?;
    ensure!(inspect(&path)?.is_file(),"invalid scene file");
    let scene=scene_data(&path)?;
    let p=Project{game,scene,
        ui:crate::source::ui(base)?,
        kits:files(base,"kits",".json",|p|json_file(p))?,
        scripts:files(base,"scripts",".psy",load_text)?,
        routes:files(base,"routes",".json",|p|json_file(p))?,
        documents:files(base,"documents",".json",|p|json_file(p))?,
        assets:files(base,"assets",".asset.json",|p|json_file(p))?,
        material_functions:files_checked(base,"material-functions",".json",world::materials::valid_wgsl_ident,|p|json_file(p))?,
        materials:files(base,"materials",".json",|p|json_file(p))?,
        material_instances:files(base,"material-instances",".json",|p|json_file(p))?,
    };
    Ok(p)
}
pub fn write(base:&Path,p:&Project)->Result<()>{
    fs::create_dir_all(base)?;
    ensure!(crate::source::inspect(base)?.is_empty(),"project directory already contains source files");
    for (k,v) in crate::source::records(p)?{atomic(local(base,&k)?,v)?;}
    Ok(())
}
pub fn compile(p:&Project)->Result<Vec<u8>>{Ok(check(p)?.0)}
/// Compile a project and open its world to check it. The run stands at tick 0
/// with the project's own seed and no player. `begin` takes it on from there.
pub fn check(p:&Project)->Result<(Vec<u8>,Run)>{
    let valid=p.valid().map_err(anyhow::Error::msg)?;
    crate::kit::validate(p)?;
    let module=world::cook_rules(&crate::kit::program(p)?).map_err(anyhow::Error::msg)?;
    // A run opens the first region of a streamed world just as the preflight
    // does, navigation included. Only a failure needs the preflight's words.
    let streamed=world::levels::stream::enabled(p);
    let preflight=||world::levels::preflight(p).map_err(anyhow::Error::msg);
    if !streamed{preflight()?;}
    match Run::of_valid(valid,&module,p.game.seed,PLAYER_NONE){
        Ok(run)=>Ok((module,run)),
        Err(e)=>{if streamed{preflight()?;}Err(anyhow::Error::msg(e))}
    }
}
/// A run at tick 0. A `checked` one of the same project and code is started
/// over for another seed or player, which keeps its world open.
pub fn begin(p:&Project,code:&[u8],checked:Option<Run>,seed:u32,seat:u8)->Result<Run>{
    if let Some(mut open)=checked&&(seed==p.game.seed&&seat==PLAYER_NONE||open.reset(seed,seat).is_ok()){return Ok(open)}
    run(p,code,seed,seat)
}
pub fn run(p:&Project,code:&[u8],seed:u32,seat:u8)->Result<Run>{Run::new(p,code,seed,seat).map_err(anyhow::Error::msg)}
pub fn cook_core(p:&Project,dir:&Path)->Result<Value>{
    cook_for(p,&std::env::current_dir()?,dir)
}
/// Takes the pages of geometry that a cook made, by the path of the file that each would be.
/// A large scene has tens of thousands. What it leaves goes to the folder of the cook.
pub(crate) trait Keep:Sync{
    fn keep(&self,pages:&mut Vec<(PathBuf,Vec<u8>)>)->Result<()>;
}
/// Pages that stay in memory for the caller of the cook.
pub(crate) type Pages=std::sync::Mutex<BTreeMap<PathBuf,Vec<u8>>>;
impl Keep for Pages{
    fn keep(&self,pages:&mut Vec<(PathBuf,Vec<u8>)>)->Result<()>{keep(self,pages,MOST_KEPT);Ok(())}
}
/// Bytes of them at most. While one level is cooked, those of the levels before it wait here.
const MOST_KEPT:usize=1<<30;
/// Move pages to `kept` until it holds `most` bytes. The rest goes to the folder.
fn keep(kept:&Pages,pages:&mut Vec<(PathBuf,Vec<u8>)>,most:usize){
    let mut kept=kept.lock().expect("pages of a cook");
    let mut size=kept.values().map(Vec::len).sum::<usize>();
    // The index of a world with cells asks for the size of the first one, the foundation.
    let rest=pages.split_off(pages.len().min(1));
    for (at,page) in rest{
        size+=page.len();
        if size<=most{kept.insert(at,page);}else{pages.push((at,page));}
    }
}
#[test]
fn pages_beyond_the_limit_go_to_the_folder(){
    let kept=Pages::default();
    let made=|k:u8|(0..4).map(|i|(PathBuf::from(format!("{k}/{i}")),vec![k;10])).collect::<Vec<_>>();
    let left=|k|{let mut pages=made(k);keep(&kept,&mut pages,50);pages.into_iter().map(|p|p.0.to_string_lossy().into_owned()).collect::<Vec<_>>()};
    assert_eq!(left(1),["1/0"]);
    assert_eq!(left(2),["2/0","2/3"]);
    assert_eq!(left(3),["3/0","3/1","3/2","3/3"]);
    assert_eq!(kept.lock().unwrap().len(),5);
}
/// Models with the same contents share the file of a page. Two threads must not write it at once.
fn one_each(pages:&mut Vec<(PathBuf,Vec<u8>)>){
    let mut seen=std::collections::HashSet::new();
    pages.retain(|(at,_)|seen.insert(at.clone()));
}
#[test]
fn a_page_of_several_models_is_written_once()->Result<()>{
    let dir=std::env::temp_dir().join(format!("engine-shared-pages-{}",std::process::id()));
    let page=|name:&str|(dir.join(name),name.as_bytes().repeat(1000));
    let mut pages=vec![page("foundation")];
    for i in 0..400{pages.push(page(["same","other"][i%2]));}
    one_each(&mut pages);
    assert_eq!(pages,["foundation","same","other"].map(page));
    fresh(&pages)?;
    for (path,data) in &pages{assert_eq!(&fs::read(path)?,data);}
    assert_eq!(fs::read_dir(&dir)?.count(),3);
    fs::remove_dir_all(dir)?;
    Ok(())
}
/// `level` names the scene among the levels of its project.
pub(crate) fn cook_scope(p:&Project,level:Option<&str>,root:&Path,dir:&Path,kept:Option<&dyn Keep>)->Result<()>{
    cook_scope_with(p,level,None,root,dir,kept)
}
/// `looks` names the last entities of `p`, one bare part each. They bring in
/// what streamed cells draw and are no placements of their own.
pub(crate) fn cook_scope_with(p:&Project,level:Option<&str>,looks:Option<&world::levels::stream::Looks>,root:&Path,dir:&Path,kept:Option<&dyn Keep>)->Result<()>{
    let mut meshes=crate::assets::meshes(root,p)?;
    let mut visuals=crate::importers::for_project(root,p)?;
    crate::surfaces::leaf_clusters::apply(root,p,&mut meshes,&mut visuals.materials)?;
    let placed=p.scene.entities.len()-looks.map_or(0,|l|l.visuals.len());
    let light=if looks.is_none(){crate::baked_light::plan(p,level,root)?}else{None};
    // The foundation asks once per referenced volume. Validate one clip at
    // a time here and retain only its packed source for art and the player.
    let gas_bytes=std::cell::Cell::new(0usize);
    let source=|asset:&world::Asset|->Result<Vec<u8>,String>{
        let data=crate::assets::bytes(root,asset).map_err(|e|e.to_string())?;
        if asset.format=="volume"{
            let bytes=world::gas::Clip::decode(&data)?.voxels.len();
            if bytes>32<<20{return Err("gas clip exceeds 32 MiB unpacked".into())}
            let total=gas_bytes.get()+bytes;
            if total>96<<20{return Err("gas clips exceed 96 MiB unpacked per foundation".into())}
            gas_bytes.set(total);
        }
        Ok(data)
    };
    let mut cooked=art::props::cook_lit(p,&meshes,visuals.models,
        Some(&source),placed,&crate::shelf::Parts::of(root),light.as_ref().map(|l|&l.ask)).map_err(anyhow::Error::msg)?;
    match light.map(|l|l.kept){
        Some(Some(kept))=>{cooked.lay(&kept).map_err(anyhow::Error::msg)?;}
        Some(None)=>{
            cooked.fill(vec![],0,[0.;4],Default::default()).map_err(anyhow::Error::msg)?;
            atomic(dir.join(crate::baked_light::ROOM),serde_json::to_vec(&json!({"blocks":cooked.room.blocks,"left":cooked.room.left,"light":cooked.index.visuals.light}))?)?;
        }
        None=>{}
    }
    if let Some(looks)=looks{
        let keys=looks.visuals.iter().map(|v|v.geometry_key()).collect::<Vec<_>>();
        cooked.index.visuals.bind_cells(&keys,&looks.places).map_err(anyhow::Error::msg)?;
        let slots=cooked.index.visuals.slots.iter().copied().collect::<std::collections::BTreeSet<_>>();
        cooked.index.traced.models.retain(|m|slots.contains(&m.slot));
        cooked.index.labels.retain(|&tag,_|tag<2000+placed as u32);
    }
    crate::surfaces::bake_with_models(root,p,&mut cooked.index,dir,visuals.materials)?;
    let mut pages=cooked.index.pages.iter().zip(std::mem::take(&mut cooked.pages))
        .map(|(meta,geom)|(&meta.name,geom))
        .chain(cooked.index.pages[0].parts.iter().map(|part|&part.name).zip(std::mem::take(&mut cooked.parts)))
        .map(|(name,geom)|(dir.join(format!("scenery/{name}.mesh")),geom)).collect::<Vec<_>>();
    one_each(&mut pages);
    if let Some(kept)=kept{kept.keep(&mut pages)?;}
    fresh(&pages)?;
    if let Some((sky,id))=p.game.environment.sky.as_ref().and_then(|s|s.asset.as_ref().map(|id|(s,id))){
        let source=crate::assets::bytes(root,&p.assets[id])?;
        let (base,background)=crate::radiance::package(&source,sky.filter)?;
        let bg_width=p.assets[id].settings["backgroundWidth"].as_u64().unwrap_or(2048) as u32;
        ensure!(background.is_some()==(bg_width>=4096),
            "sky background settings differ from the prepared source");
        atomic(dir.join("world.sky"),base)?;
        if let Some(bytes)=background{
            cooked.index.background_width=bg_width;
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
    ["liveCloth","cloth","liveGroom","groomSim","breakable"].into_iter().filter_map(|key|{
        let value=[Some(settings),settings.get("recipe")].into_iter().flatten().find_map(|v|v.get(key))?;
        (value.is_boolean()||value.is_object()).then(||(key,value.clone()))
    }).collect()
}
/// The bones of a prepared model that cutscenes find by their role, where the player looks for them.
pub(crate) fn named_roles(settings:&Value,named:&std::collections::BTreeSet<String>)->Option<Value>{
    let all=settings["character"]["skeleton"]["roles"].as_object()?;
    let kept=all.iter().filter(|(role,_)|named.contains(*role)).map(|(k,v)|(k.clone(),v.clone())).collect::<serde_json::Map<_,_>>();
    (!kept.is_empty()).then(||json!({"skeleton":{"roles":kept}}))
}
fn retain_bones(root:&Path,model:&world::Asset)->Result<Option<Value>>{
    let Some(binding)=model.settings.get(world::visual::bones::asset::FIELD) else{
        return Ok(None);
    };
    let data=crate::importers::imported_mesh(root,model)?;
    let (mesh,rig)=data.mesh_ids();
    ensure!(
        binding["sourceDigest"]==model.digest && binding["meshId"]==mesh && binding["rigId"]==rig,
        "stale animation pin on model asset"
    );
    Ok(Some(binding.clone()))
}
pub fn strip_world(p:&Project,root:&Path)->Result<Project>{
    let mut c=p.clone();
    crate::plugin::global_author_registry().cook_project(root,&mut c)?;
    // Before the parts go that use them.
    let used=c.assets.keys().filter(|k|!crate::assets::users(&c,k).is_empty()).cloned().collect::<std::collections::BTreeSet<_>>();
    // A streamed world stamps its cells from prefabs while it runs.
    let stamped=p.game.play.as_ref().and_then(|v|v.levels.as_ref()?.cells.as_ref()?.stream.as_ref()).map(|s|s.stamps.iter().map(|v|v.prefab.clone()).collect::<Vec<_>>()).unwrap_or_default();
    c.scene.recipes.clear();c.scene.instances.clear();c.scene.prefabs.retain(|k,_|stamped.contains(k));
    c.ui=Value::Null;
    c.routes.clear();c.documents.clear(); c.scripts.clear();c.scripts.insert(c.game.rules.clone(),String::new());
    if let Some(sdk)=c.game.play.as_ref().and_then(|v|v.sdk.as_ref()){
        for b in sdk.behaviors.values(){c.scripts.insert(b.script.clone(),String::new());}
        for key in sdk.libraries.values(){c.scripts.insert(key.clone(),String::new());}
    }
    for kit in c.kits.values_mut(){
        *kit=Value::Null;
    }
    // First-class materials, instances and functions are retained verbatim on `c`
    // into world.json, and assets::users(p, k) transitively keeps surfaces they reference.
    // The player gets baked light with the geometry of its level.
    c.assets.retain(|k,a|a.format!=crate::baked_light::FORMAT&&used.contains(k));
    let named=world::cutscene::roles(p);
    for asset in c.assets.values_mut(){
        let binding=retain_bones(root,asset)?;
        let live=live_simulation(&asset.settings);
        let roles=named_roles(&asset.settings,&named);
        asset.source.clear();asset.settings=if asset.format=="wav"{
            let mut meta=serde_json::json!({"cue":asset.settings["cue"],"caption":asset.settings["caption"]});
            // Tracked voices reconstruct source frames and rate in the player.
            for kind in ["pcm","stream"]{
                if let Some(info)=asset.settings.get(kind){meta[kind]=info.clone()}
            }
            meta
        // The player builds its light profile texture from the raster.
        }else if asset.format=="profile"{serde_json::json!({"profile":asset.settings["profile"]})}
        else if let Some(m)=asset.settings.get("motion"){serde_json::json!({"motion":m})}else{Value::Null};
        if let Some(data)=binding{asset.settings[world::visual::bones::asset::FIELD]=data;}
        for(key,value) in live{asset.settings[key]=value;}
        if let Some(character)=roles{asset.settings["character"]=character;}
    }
    Ok(c)
}
pub fn cook_for(p:&Project,root:&Path,dir:&Path)->Result<Value>{
    cook_keeping(p,root,dir,None)
}
pub(crate) fn cook_keeping(p:&Project,root:&Path,dir:&Path,kept:Option<&dyn Keep>)->Result<Value>{
    let bytes=compile(p)?;
    crate::assets::check_rights(p)?;
    crate::assets::check_sources(root,p)?;
    crate::levels::cook(p,root,dir,kept)?;
    let c=strip_world(p,root)?;
    atomic(dir.join("world.json"),serde_json::to_vec(&c)?)?;
    atomic(dir.join("orders.psbc"),&bytes)?;
    Ok(json!({"world":world::fingerprint(&c),"module":world::digest(&bytes),"entities":p.scene.entities.len()}))
}
pub fn play(p:&Project,code:&[u8],route:&Value)->Result<Value>{play_from(p,code,None,route)}
/// Check a project and play a route in the world that the check opened.
pub fn check_and_play(p:&Project,route:&Value)->Result<Value>{
    let (code,run)=check(p)?;
    play_from(p,&code,Some(run),route)
}
fn play_from(p:&Project,code:&[u8],checked:Option<Run>,route:&Value)->Result<Value>{
    let seat=route["seat"].as_u64().unwrap_or(255).try_into()?;
    let seed=route["seed"].as_u64().unwrap_or(p.game.seed as u64).try_into()?;
    let mut run=begin(p,code,checked,seed,seat)?;
    if let Some(inputs)=route["commands"].as_array(){
        for v in inputs{
            let command:Command=serde_json::from_value(v.clone())?;
            run.enqueue(command).map_err(anyhow::Error::msg)?;
        }
    }
    if !route["recording"].is_null(){
        let r:Recording=serde_json::from_value(route["recording"].clone())?;
        crate::runner::follow(&mut run,&r,&mut |_|Ok(()))?;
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
              "objective"=>json!(run.state.result.as_ref().map(|r|&r.reason)),
              "digest"=>json!(run.state.digest()),
              "eventCount"=>json!(run.events.len()),
              "level"=>json!(run.active_level().map(|v|&v.id)),
              k if k.starts_with("level/")=>run.level_view().and_then(|v|v.pointer(&k[5..]).cloned()).with_context(||format!("missing level assertion {k}"))?,
              "state"=>json!(run.state.play.as_ref().map(|g|&g.state)),
              k if k.starts_with("state/")||k.starts_with("ui/")=>{
                 let play=run.state.play.as_ref().context("state assertions need a scripted game")?;
                 let (base,field)=if k.starts_with("ui/"){(&play.ui,&k[2..])}else{(&*play.state,&k[5..])};
                 base.pointer(field).cloned().with_context(||format!("assertion references missing field {k}"))?
              }
              k if k.starts_with("events/")=>json!(run.events.iter().filter(|e|e.kind==&k[7..]).count()),
              _=>bail!("unknown assertion {k}")
            };
            let pass=&value==expected;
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
    ensure!(p.game.play.is_some(),"game.play is required");
    compile(p)?;
    Ok(())
}
pub fn template(name:&str)->Result<Project>{
    ensure!(name=="blank","only the blank template is supported");
    let mut p:Project=serde_json::from_value(json!({
        "game":{"schema":world::ENGINE_API,"id":"blank","name":"Untitled","scene":"main","seed":1,
            "tickLimit":world::MAX_PLAY_TICKS,"rules":"game",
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
    Ok(p)
}
#[cfg(test)]
mod template_tests {
    use super::*;
    #[test]
    fn starting_projects_do_not_depend_on_another_projects_asset_grants() -> Result<()> {
        for id in ["blank"] {
            let p=template(id)?;
            assert_eq!(p.game.tick_limit,world::MAX_PLAY_TICKS);
            assert!(p.assets.is_empty());
            assert!(p.ui["fonts"].as_object().unwrap().values().all(|v|v=="builtin:mono"));
            assert!(p.ui["images"].as_object().is_none_or(|m|m.is_empty()));
            assert!(crate::audio::file_users(&p,"score").is_empty());
            assert!(!crate::ui::cook(&p,Path::new("."))?.is_empty());
        }
        Ok(())
    }
    #[test]
    fn a_new_games_menu_names_a_save_of_another_version() -> Result<()> {
        let p=template("blank")?;
        let mut view=interface::Surface::load(&crate::ui::cook(&p,Path::new("."))?).map_err(anyhow::Error::msg)?;
        let mut line=|time:f32,saved:bool,others:Value|->Result<Option<String>>{
            let model=json!({"phase":"menu","title":"T","description":"D","settings":{"sound":true},"hasSave":saved,"otherSaves":others,"persistence":{"mode":"none"}});
            view.update(&model,Default::default(),time,None).map_err(anyhow::Error::msg)?;
            let nodes=view.inspect(0,200,true);
            Ok(nodes["rows"].as_array().unwrap().iter().find(|n|n["id"]=="other-saves").map(Value::to_string))
        };
        let old=json!([{"slot":"local","reason":"version","tick":900,"build":"b","refused":true}]);
        assert_eq!(line(0.,false,json!([]))?,None);
        let untried=json!([{"slot":"camp","reason":"version","tick":900,"build":"b","refused":false}]);
        assert_eq!(line(0.5,false,untried)?,None);
        assert!(line(1.,false,old.clone())?.unwrap().contains("from another version"));
        assert!(line(2.,false,json!([{"slot":"local","reason":"damaged"}]))?.unwrap().contains("damaged"));
        assert_eq!(line(3.,true,old)?,None);
        Ok(())
    }
    #[test]
    fn a_new_games_menu_shows_a_save_that_opens() -> Result<()> {
        let p=template("blank")?;
        for phase in ["menu","paused"]{
            let mut view=interface::Surface::load(&crate::ui::cook(&p,Path::new("."))?).map_err(anyhow::Error::msg)?;
            let mut frame=|time:f32,opening:Value|->Result<Vec<String>>{
                let model=json!({"phase":phase,"title":"T","description":"D","settings":{"sound":true},"hasSave":true,"persistence":{"mode":"none"},"opening":opening});
                view.update(&model,Default::default(),time,None).map_err(anyhow::Error::msg)?;
                if time==2.{view.event(&json!({"type":"key","key":"Escape"})).map_err(anyhow::Error::msg)?;}
                Ok(view.tree.nodes.iter().filter(|n|n.visible).map(|n|n.id.clone()).collect())
            };
            let has=|ids:&[String],id:&str|ids.iter().any(|i|i==id);
            assert!(!has(&frame(0.,Value::Null)?,"opening-save"));
            let ids=frame(1.,json!({"kind":"load","slot":"local","tick":600,"ticks":2400}))?;
            assert!(has(&ids,"opening-save")&&has(&ids,"cancelLoad")&&!has(&ids,"engine-opening"),"{phase}: {ids:?}");
            frame(2.,json!({"kind":"load","slot":"local","tick":1200,"ticks":2400}))?;
            assert!(!has(&frame(3.,Value::Null)?,"opening-save"));
            assert_eq!(view.take_commands().iter().map(|c|c["name"].clone()).collect::<Vec<_>>(),["cancelLoad"],"{phase}");
        }
        Ok(())
    }
    #[test]
    fn a_new_games_message_leaves_room_for_captions() -> Result<()> {
        let p=template("blank")?;
        let mut view=interface::Surface::load(&crate::ui::cook(&p,Path::new("."))?).map_err(anyhow::Error::msg)?;
        for (i,size) in [[1280.,720.],[960.,540.],[667.,375.],[375.,667.]].into_iter().enumerate(){
            let model=json!({"phase":"playing","settings":{},"hud":{"message":"Space skips"},"caption":"A line that somebody says"});
            view.update(&model,interface::Viewport{size,..Default::default()},i as f32*16.,None).map_err(anyhow::Error::msg)?;
            let at=|text:&str|view.tree.nodes.iter().find(|n|n.text==text).map(|n|n.bounds).unwrap();
            let (message,caption)=(at("Space skips"),at("A line that somebody says"));
            assert!(caption.y+caption.height<=message.y&&message.y+message.height<=size[1],"{size:?}: {caption:?} {message:?}");
        }
        Ok(())
    }
    #[test]
    fn json_file_and_source_inspect_accept_records_above_32_mib() -> Result<()> {
        let dir=std::env::temp_dir().join(format!(
            "pe-large-json-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos()
        ));
        fs::create_dir_all(&dir)?;
        let result=(||->Result<()>{
            let mut p=template("blank")?;
            let big="x".repeat(33*1024*1024);
            p.documents.insert("bigdoc".into(),json!({"blob":big}));
            write(&dir,&p)?;
            // Streaming json_file reads >32 MiB JSON without an arbitrary ceiling.
            let loaded:Value=json_file(dir.join("documents/bigdoc.json"))?;
            assert_eq!(loaded["blob"].as_str().unwrap().len(),33*1024*1024);
            // source::inspect hashes >32 MiB non-scene project records cleanly.
            let snap=crate::source::inspect(&dir)?;
            assert!(snap.contains_key("documents/bigdoc.json"));
            let reloaded=read(&dir)?;
            assert_eq!(reloaded.documents["bigdoc"]["blob"].as_str().unwrap().len(),33*1024*1024);
            Ok(())
        })();
        let _=fs::remove_dir_all(&dir);
        result
    }
}
