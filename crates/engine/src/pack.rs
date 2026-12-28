//! Static browser delivery. No project paths, authoring commands or server APIs in the player.
use anyhow::{Result,Context,ensure,bail};
use std::{borrow::Cow,path::{Path,PathBuf},fs,collections::BTreeMap,io::{Read,Write}};
use serde_json::{Value,json};
use sha2::{Sha256,Digest};
use flate2::{Compression,write::GzEncoder};
use super::{desktop::{Os,Player},project::{atomic,local,cook_keeping,put,settle}};
use world::{Project,Release};

#[path="pack_client.rs"]
mod client_abi;
#[path="pack_reuse.rs"]
mod reuse;
pub(crate) use reuse::{Previous, ReuseMode};
#[path="pack_wire.rs"]
mod wire;
pub use wire::{WIRE_FORMAT,warm_player};
pub(crate) const NOTICES:&str="THIRD-PARTY-NOTICES.txt";
/// Run `work` on every item on several threads. Results keep their order, and
/// the first failure in that order is returned. A streamed world exports many
/// thousand small files, and on Windows each one waits for the virus scanner.
pub(crate) fn each<T:Sync,R:Send>(items:&[T],work:impl Fn(&T)->Result<R>+Sync)->Result<Vec<R>>{
    each_of(items,usize::MAX,work)
}
/// Threads that give new names to files. One folder takes one name at a time, so more
/// only get in each other's way, and Windows takes twice as long with 24 as with 4.
pub(crate) const NAMING:usize=4;
/// `each` on at most `most` threads.
pub(crate) fn each_of<T:Sync,R:Send>(items:&[T],most:usize,work:impl Fn(&T)->Result<R>+Sync)->Result<Vec<R>>{
    use std::sync::atomic::{AtomicUsize,Ordering};
    let threads=std::thread::available_parallelism().map_or(1,|n|n.get()).min(most).min(items.len()/2);
    if threads<2{return items.iter().map(work).collect()}
    let next=AtomicUsize::new(0);
    let mut done=std::thread::scope(|scope|{
        let hands=(0..threads).map(|_|scope.spawn(||{
            let mut done=vec![];
            while let i=next.fetch_add(1,Ordering::Relaxed)&&let Some(item)=items.get(i){
                let out=work(item);
                // Every earlier item is already taken, so stop taking more.
                if out.is_err(){next.fetch_max(items.len(),Ordering::Relaxed);}
                done.push((i,out));
            }
            done
        })).collect::<Vec<_>>();
        hands.into_iter().flat_map(|h|h.join().unwrap_or_else(|e|std::panic::resume_unwind(e))).collect::<Vec<_>>()
    });
    done.sort_by_key(|(i,_)|*i);
    done.into_iter().map(|(_,out)|out).collect()
}
/// How far an export is, for whoever waits for it.
#[derive(Default)]
pub(crate) struct Steps{begun:std::sync::atomic::AtomicBool,files:std::sync::atomic::AtomicUsize,packed:std::sync::atomic::AtomicUsize,
    /// What the ID of the build was made from.
    pub(crate) parts:std::sync::Mutex<Option<crate::live::Parts>>}
impl Steps{
    fn begin(&self){self.begun.store(true,std::sync::atomic::Ordering::Relaxed)}
    fn pack(&self,files:usize){self.files.store(files,std::sync::atomic::Ordering::Relaxed)}
    fn packed(&self){self.packed.fetch_add(1,std::sync::atomic::Ordering::Relaxed);}
    /// None before the export begins.
    pub(crate) fn report(&self)->Option<Value>{
        let [files,packed]=[&self.files,&self.packed].map(|n|n.load(std::sync::atomic::Ordering::Relaxed));
        self.begun.load(std::sync::atomic::Ordering::Relaxed).then(||
            if files==0{json!({"phase":"content"})}else{json!({"phase":"files","completed":packed,"total":files})})
    }
}
fn check_notices(data:&[u8])->Result<()>{
    ensure!(std::str::from_utf8(data).is_ok_and(|s|!s.trim().is_empty()),"empty or invalid UTF-8 in {NOTICES}");
    Ok(())
}
pub(crate) fn require_notices(manifest:&Value)->Result<()>{
    ensure!(manifest["files"][NOTICES]["startup"]==false,
        "missing deferred {NOTICES}, rebuild with build.create before exporting");
    Ok(())
}
pub(crate) fn check_notice_link(html:&str,folder:&str,present:bool)->Result<()>{
    // Old sealed builds without a link or sidecar remain verifiable.
    if present||html.contains(r#"<link rel="license""#){
        ensure!(present&&html.contains(&format!(r#"<link rel="license" href="{folder}/{NOTICES}">"#)),
            "missing or inconsistent {NOTICES} link and manifest entry");
    }
    Ok(())
}
// A release is relocatable. Do not bake the builder's home directory into it.
fn install_root(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    if dir.ends_with("bin") { return dir.parent().map(Path::to_owned); }
    // Cargo profile, target triple and/or deps may follow the target directory.
    dir.ancestors().take(4).find(|part|part.ends_with("target"))
        .and_then(Path::parent).map(Path::to_owned)
}
pub fn state_root() -> PathBuf {
    if let Some(dir) = std::env::var_os("ENGINE_STATE") { return PathBuf::from(dir); }
    let home = root();
    if home.join("distribution.json").is_file() {
        if let Some(versions) = home.parent().filter(|p|p.ends_with("versions"))
            && let Some(prefix) = versions.parent() {
            return prefix.join("state");
        }
        let base = ["XDG_STATE_HOME","LOCALAPPDATA","HOME","USERPROFILE"].iter()
            .find_map(std::env::var_os).map(PathBuf::from)
            .expect("set ENGINE_STATE for this account");
        return base.join(".psychoengine").join("state");
    }
    home.join(".engine")
}
pub fn root() -> PathBuf {
    if let Some(home) = std::env::var_os("ENGINE_HOME") { return PathBuf::from(home); }
    let exe=std::env::current_exe().expect("executable location unavailable, set ENGINE_HOME");
    if let Some(home)=install_root(&exe) { return home; }
    #[cfg(debug_assertions)]
    return Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    #[cfg(not(debug_assertions))]
    exe.parent().expect("set ENGINE_HOME").to_owned()
}
#[test]
fn runtime_uses_installation_not_build_paths() {
    for file in ["tree/bin/outer-engine","tree/target/release/engine",
                 "tree/target/debug/deps/engine-test","tree/target/host188/engine",
                 "tree/target/aarch64-apple-darwin/release/deps/test"] {
        assert_eq!(install_root(Path::new(file)),Some(PathBuf::from("tree")));
    }
    assert_eq!(install_root(Path::new("elsewhere/engine")),None);
}
pub fn sha(bytes:&[u8])->String{hex(&Sha256::digest(bytes))}
pub(crate) fn hex(digest:&[u8])->String{digest.iter().map(|b|format!("{b:02x}")).collect()}
pub fn mime(name:&str)->&'static str{
    match name.rsplit('.').next().unwrap_or(""){
      "html"=>"text/html; charset=utf-8","js"|"mjs"=>"text/javascript; charset=utf-8","json"=>"application/json",
      "svg"=>"image/svg+xml","woff2"=>"font/woff2","png"=>"image/png","css"=>"text/css; charset=utf-8","wasm"=>"application/wasm",
      "txt"=>"text/plain; charset=utf-8","wav"=>"audio/wav","ogg"=>"audio/ogg",
      _=>"application/octet-stream"
    }
}
fn gz(bytes:&[u8])->Result<Vec<u8>>{
 let mut out=GzEncoder::new(vec![],Compression::new(6));out.write_all(bytes)?;Ok(out.finish()?)
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExportOptions {
    pub compressed_only: bool,
    pub max_file_bytes: Option<u64>,
    /// Files without compressed copies, for a build that no web server ever sends.
    pub(crate) originals: bool,
}
impl ExportOptions {
    /// Named ceilings can be tightened, but never silently relaxed.
    pub fn from_args(args: &Value) -> Result<Self> {
        let profile = match args.get("deliveryProfile") {
            None => "portable",
            Some(value) => value.as_str().context("expected string deliveryProfile")?,
        };
        let ceiling = match profile {
            "portable" => None,
            "static-10mib" => Some(10 * 1024 * 1024),
            "static-25mib" => Some(25 * 1024 * 1024),
            _ => bail!("unknown deliveryProfile {profile}, choose portable, static-10mib or static-25mib"),
        };
        let max_file_bytes = match args.get("maxFileBytes") {
            None | Some(Value::Null) => ceiling,
            Some(v) => {
                let bytes = v.as_u64().context("expected non-negative integer maxFileBytes")?;
                ensure!(ceiling.is_none_or(|max| bytes <= max),
                    "maxFileBytes exceeds the {profile} limit");
                Some(bytes)
            }
        };
        let options = Self {
            compressed_only: match args.get("compressedOnly") {
                Some(v) => v.as_bool().context("expected boolean compressedOnly")?,
                None => false,
            },
            max_file_bytes,
            originals: false,
        };
        options.validate()?;
        Ok(options)
    }
    pub fn active(self) -> bool {
        self.compressed_only || self.max_file_bytes.is_some()
    }
    pub fn validate(self) -> Result<()> {
        if let Some(limit) = self.max_file_bytes {
            ensure!(limit >= 1024, "maxFileBytes must be at least 1024");
        }
        Ok(())
    }
}
fn check_limit(name: &str, bytes: usize, limit: Option<u64>) -> Result<()> {
    if let Some(max) = limit {
        ensure!(
            bytes as u64 <= max,
            "export file {name} ({bytes} bytes) exceeds maxFileBytes ({max})"
        );
    }
    Ok(())
}
fn decode_brotli(data: &[u8], expected_bytes: u64, name: &str) -> Result<Vec<u8>> {
    let mut decoded = Vec::new();
    brotli::Decompressor::new(data, 16384)
        .take(expected_bytes + 1)
        .read_to_end(&mut decoded)?;
    ensure!(decoded.len() as u64 == expected_bytes, "Brotli length mismatch: {name}");
    Ok(decoded)
}
pub(crate) fn read_logical(root: &Path, rel: &str, entry: Option<&Value>) -> Result<Vec<u8>> {
    if let Some(item) = entry.filter(|e| e["brotli"]["only"] == 1) {
        let expected = item["bytes"].as_u64().context("missing manifest bytes")?;
        let data = fs::read(local(root, &format!("{rel}.br"))?)
            .with_context(|| format!("cannot read build file {rel}.br"))?;
        return decode_brotli(&data, expected, rel);
    }
    fs::read(local(root, rel)?).with_context(|| format!("cannot read build file {rel}"))
}
fn emit_compressed_only(
    dir: &Path,
    name: &str,
    data: &[u8],
    stream: &[u8],
    startup: bool,
    limit: Option<u64>,
    write: Keep,
) -> Result<Value> {
    let br_name = format!("{name}.br");
    check_limit(&br_name, stream.len(), limit)?;
    for stale in [name.to_owned(), format!("{name}.gz")] {
        let path = local(dir, &stale)?;
        if path.is_file() {
            fs::remove_file(path)?;
        }
    }
    write(&local(dir, &br_name)?, stream)?;
    Ok(json!({
        "path": name,
        "sha256": sha(data),
        "bytes": data.len(),
        "transfer": stream.len(),
        "startup": startup,
        "type": mime(name),
        "brotli": {
            "bytes": stream.len(),
            "sha256": sha(stream),
            "direct": 1,
            "only": 1
        }
    }))
}
fn emit(dir:&Path,name:&str,data:&[u8],startup:bool)->Result<Value>{
    emit_with_options(dir,name,data,startup,ExportOptions::default())
}
/// How a file of a build reaches the drive.
type Keep=fn(&Path,&[u8])->Result<()>;
/// One of the many files that count only once the manifest names them, see `put`.
fn sealed_later(path:&Path,data:&[u8])->Result<()>{
    fs::create_dir_all(path.parent().context("no parent")?)?;
    put(path,data)
}
fn emit_with_options(dir:&Path,name:&str,data:&[u8],startup:bool,options:ExportOptions)->Result<Value>{
    emit_by(dir,name,data,startup,options,|path,data|atomic(path,data))
}
fn emit_by(dir:&Path,name:&str,data:&[u8],startup:bool,options:ExportOptions,write:Keep)->Result<Value>{
   let is_discovery=name.ends_with("/manifest.json")||name=="manifest.json"||name=="index.html";
   let can_only=!is_discovery&&wire::standalone(name,data.len());
   if options.compressed_only&&can_only{
       let stream=wire::stream(name,data)?;
       if stream.len()<data.len(){
           return emit_compressed_only(dir,name,data,&stream,startup,options.max_file_bytes,write);
       }
   }
   if options.originals&&!is_discovery{
       check_limit(name,data.len(),options.max_file_bytes)?;
       write(&local(dir,name)?,data)?;
       return Ok(json!({"path":name,"sha256":sha(data),"bytes":data.len(),"transfer":data.len(),"startup":startup,"type":mime(name)}));
   }
   let compressed=gz(data)?;
   if !options.compressed_only&&can_only
       &&options.max_file_bytes.is_some_and(|max|data.len() as u64>max||compressed.len() as u64>max)
   {
       let stream=wire::stream(name,data)?;
       if stream.len()<data.len(){
           return emit_compressed_only(dir,name,data,&stream,startup,options.max_file_bytes,write);
       }
   }
   check_limit(name,data.len(),options.max_file_bytes)?;
   check_limit(&format!("{name}.gz"),compressed.len(),options.max_file_bytes)?;
   let path=local(dir,name)?;
   write(&path,data)?;
   write(&local(dir,&format!("{name}.gz"))?,&compressed)?;
   let mut item=json!({"path":name,"sha256":sha(data),"bytes":data.len(),"transfer":compressed.len(),"gzipSha256":sha(&compressed),"startup":startup,"type":mime(name)});
   // Brotli for large, blocking resources. Retain gzip and the uncompressed
   // representation so a basic static host can still run the same build.
   if startup && data.len()>=32768 && !is_discovery {
       let stream=wire::stream(name,data)?;
       if stream.len()<compressed.len(){
           check_limit(&format!("{name}.br"),stream.len(),options.max_file_bytes)?;
           item["brotli"]=json!({"bytes":stream.len(),"sha256":sha(&stream)});
           if wire::direct(name,data.len(),compressed.len(),stream.len()){item["brotli"]["direct"]=json!(1);}
           write(&local(dir,&format!("{name}.br"))?,&stream)?;
       }
   }
   Ok(item)
}
/// The ID of a build: its page, and every file by its name and digest, in the order of the names.
pub(crate) fn identity<'a>(template:&str,originals:bool,parts:impl Iterator<Item=(&'a str,[u8;32])>)->String{
   let mut hash=blake3::Hasher::new();hash.update(WIRE_FORMAT.as_bytes());if originals{hash.update(b"originals");}hash.update(template.as_bytes());hash.update(crate::VERSION.as_bytes());
   for (name,digest) in parts{hash.update(name.as_bytes());hash.update(&digest);}
   hash.finalize().to_hex().as_str()[..20].to_string()
}
fn template_name(p:&Project)->&'static str{if p.ui.is_null(){"arcade.html"}else{"platform.html"}}
/// The page around a game, before a build puts its ID and title in.
pub(crate) fn template(p:&Project)->Result<String>{
   Ok(fs::read_to_string(root().join("web").join(template_name(p)))?)
}
pub(crate) fn page(template:&str,build:&str,p:&Project)->String{
   let title=p.game.name.replace('&',"&amp;").replace('<',"&lt;").replace('>',"&gt;").replace('"',"&quot;");
   template.replace("{{APP}}",&format!("app-{build}")).replace("{{BUILD}}",build).replace("{{TITLE}}",&title)
}
pub fn export(p:&Project,dest:&Path)->Result<Value>{
   export_for(p,&std::env::current_dir()?,dest)
}
/// Refuse a web player that can't run the scripts that this engine compiles.
fn runs(player:&[u8])->Result<()>{
   match crate::desktop::misfit(player){
      None=>Ok(()),
      Some(why)=>bail!("the web player in target/client {why}. Build both with ./scripts/build.sh"),
   }
}
/// An opt-in local player. Both variants use the same two sealed file names.
pub fn web_threads_enabled()->bool{
    std::env::var_os("PE_WEB_THREADS").is_some_and(|value|value=="1")
}
fn web_client(home:&Path)->Result<PathBuf>{
    if !web_threads_enabled(){return Ok(home.join("target/client"))}
    let Some(dir)=std::env::var_os("PE_WEB_CLIENT") else{return Ok(home.join("target/client-threaded"))};
    let dir=PathBuf::from(dir);
    ensure!(dir.is_absolute(),"PE_WEB_CLIENT must be an absolute path to the custom threaded player");
    Ok(dir)
}
pub fn frontend()->Result<BTreeMap<String,Vec<u8>>>{
    load_frontend(None,true)
}

pub(crate) fn build_frontend(p:&Project)->Result<BTreeMap<String,Vec<u8>>>{
    // Jobs marked native cannot be published by export.web.
    load_frontend(Some(p),!p.budgets().is_native())
}

fn transfer_reader(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .with_context(|| format!("missing {}, rebuild with scripts/wasm.sh web", path.display()))?
        .take(1_048_577).read_to_end(&mut bytes)?;
    client_abi::transfer_client(&bytes)?;
    Ok(bytes)
}

fn load_frontend(project:Option<&Project>,browser:bool)->Result<BTreeMap<String,Vec<u8>>>{
   let home=root();let web=home.join("web");let client=web_client(&home)?;
   ensure!(client.join("player_bg.wasm").is_file()&&client.join("player.js").is_file(),
           "missing WebAssembly player in {}, run scripts/wasm.sh web with the same PE_WEB_THREADS setting",client.display());

   let mut files=BTreeMap::new();
   for file in ["player.js","player_bg.wasm"]{
      files.insert(file.to_string(),fs::read(client.join(file))?);
   }
   if web_threads_enabled(){
      // Reject an ordinary module or glue mixed into a threaded staging directory.
      let destroy=b"__wbindgen_thread_destroy";
      ensure!(std::str::from_utf8(&files["player.js"])?.contains("thread_stack_size")
              &&files["player_bg.wasm"].windows(destroy.len()).any(|w|w==destroy),
              "expected threaded wasm-bindgen output in {}",client.display());
   }
   runs(&files["player_bg.wasm"])?;
   for entry in fs::read_dir(&web)?{
      let e=entry?;let name=e.file_name().to_string_lossy().to_string();
      if name=="network.mjs"||name=="network-render.mjs"{continue}
      if !e.file_type()?.is_file()||!["mjs","svg","woff2","css","txt"].contains(&name.rsplit('.').next().unwrap_or("")){continue}
      files.insert(name,fs::read(e.path())?);
   }
   for name in ["arcade.html","platform.html"]{files.insert(name.into(),fs::read(web.join(name))?);}
   ensure!(files.contains_key(NOTICES),"missing web/{NOTICES}");
   if files.get("runtime.mjs").is_some_and(|src|client_abi::needs_transfer(src)){
       // Custom linked players can use the engine's identical standalone reader.
       let own=client.join("transfer.wasm");
       let reader=if own.is_file()||!web_threads_enabled(){own}else{home.join("target/client/transfer.wasm")};
       files.insert("transfer.wasm".into(),transfer_reader(&reader)?);
   }
   if browser {
      let mode=project.map(|p|{
          if p.ui.is_null(){client_abi::Surface::Arcade}
          else if p.ui["plane"].is_object(){client_abi::Surface::Planar}
          else{client_abi::Surface::Spatial}
      });
      client_abi::verify(&files,&client,web_threads_enabled(),mode)?;
   }
   Ok(files)
}
pub fn export_for(p:&Project,project_dir:&Path,dest:&Path)->Result<Value>{
    export_for_with_options(p,project_dir,dest,ExportOptions::default())
}
pub fn export_for_with_options(p:&Project,project_dir:&Path,dest:&Path,options:ExportOptions)->Result<Value>{
    export_incremental_with_options(p,project_dir,dest,load_frontend(Some(p),true)?,None,options,&Steps::default())
}
/// Direct desktop exports use the sealed game data from an intermediate
/// package. Browser assets never enter the desktop manifest. Keep this
/// exception private to the staging step, including for a web-capable project.
pub fn export_desktop_project(
    p:&Project, project_dir:&Path, staged:&Path, dest:&Path, player:&Player, options:&NativeOptions
)->Result<(Value,Value)>{
    ensure!(!dest.exists(),"destination exists. Choose an unused directory");
    ensure!(!staged.exists(),"{} is in the way. Remove it or choose another output",staged.display());
    let web=export_incremental_with_options(
        p,project_dir,staged,load_frontend(None,false)?,None,ExportOptions::default(),&Steps::default(),
    )?;
    let stage=Staging(staged.to_path_buf());
    fs::create_dir_all(dest)?;
    let made=export_native(&stage.0,dest,player,options)
        .inspect_err(|_|{let _=fs::remove_dir_all(dest);})?;
    Ok((web,made))
}
#[path="cook_folder.rs"]mod cook_folder;
struct Staging(PathBuf);
impl Drop for Staging{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
pub fn export_with(p:&Project,project_dir:&Path,dest:&Path,files:BTreeMap<String,Vec<u8>>)->Result<Value>{
    export_incremental(p,project_dir,dest,files,None,&Steps::default())
}
pub(crate) fn export_incremental(p:&Project,project_dir:&Path,dest:&Path,files:BTreeMap<String,Vec<u8>>,previous:Option<Previous>,steps:&Steps)->Result<Value>{
    export_incremental_with_options(p,project_dir,dest,files,previous,ExportOptions::default(),steps)
}
pub(crate) fn export_incremental_with_options(p:&Project,project_dir:&Path,dest:&Path,mut files:BTreeMap<String,Vec<u8>>,previous:Option<Previous>,mut options:ExportOptions,steps:&Steps)->Result<Value>{
   steps.begin();
   options.validate()?;
   // `export.web` refuses a build for the desktop, so nothing would ever ask for
   // the compressed copies. A city has 65,000 files, and theirs took 2 GB.
   options.originals=p.budgets().is_native()&&!options.active();
   ensure!(previous.is_none()||!dest.exists(),"reuse requires an empty staging area");
   let mut reuse=reuse::Reuse::default();
   reuse.originals=options.originals;
   let mut crowded=None;
   reuse.previous=if options.active(){None}else{previous};
   let portable=!p.ui.is_null();
   let planar=p.ui["plane"].is_object();
   let template=String::from_utf8(files.remove(template_name(p)).context("missing HTML template")?)?;
   check_notices(files.get(NOTICES).with_context(||format!("missing web/{NOTICES}"))?)?;
   check_notice_link(&template,"{{APP}}",true)?;
   for file in ["arcade.html","platform.html"]{files.remove(file);}
   if portable{
       files.retain(|name,_|matches!(name.as_str(),NOTICES|"platform.mjs"|"resolution.mjs"|"input.mjs"|"storage.mjs"|"progress.mjs"|"audio.mjs"|"audio-graphs.mjs"|"audio-worklet.mjs"|"runtime.mjs"|"presentation.mjs"|"pipelines.mjs"|"embed.mjs"|"transfer.mjs"|"transfer.wasm"|"levels.mjs"|"keep.mjs"|"player.js"|"player_bg.wasm"|"materials.mjs"|"support.mjs"|"xr.mjs"));
       let main=files.remove("platform.mjs").context("missing portable player")?;
       files.insert("main.mjs".into(),main);
   }else{
       for (file,name) in [("arcade.css","style.css"),("arcade.mjs","main.mjs")]{
           let bytes=files.remove(file).context("missing game player")?;
           files.insert(name.into(),bytes);
       }
       for file in ["platform.mjs","resolution.mjs","xr.mjs"]{files.remove(file);}
   }
   let audio=crate::audio::linked(p, &crate::audio::effective(p))?;
   // File voices, presets and graphs all use the same output transport.
   let folder=cook_folder::CookFolder::new(&std::env::temp_dir())?;
   let temp=folder.path();
   let kept=super::project::Pages::default();
   let scene=cook_keeping(p,project_dir,temp,Some(&kept))?;
   let mut kept=kept.into_inner().expect("pages of a cook");
   let mut take=|name:&str|->Result<Vec<u8>>{
       if let Some(page)=kept.remove(&temp.join(name)){return Ok(page)}
       Ok(fs::read(local(temp,name)?)?)
   };
   crate::levels::collect(p,temp,&mut files,&mut take)?;
   for name in ["scenery.json","orders.psbc","world.json"]{files.insert(name.into(),fs::read(local(temp,name)?)?);}
   if world::levels::stream::cooked::budget(p)>0{
       // Key the cache to the same stripped world the player will deserialize.
       let compiled:world::Project=world::parse_json_slice(&files["world.json"]).map_err(anyhow::Error::msg)?;
       if let Some(bytes)=world::levels::stream::cooked::bake(&compiled).map_err(anyhow::Error::msg)?{
           files.insert(world::levels::stream::cooked::FILE.into(),bytes);
       }
   }
   for name in ["world.sky","background.sky"]{
      if temp.join(name).is_file(){files.insert(name.into(),fs::read(temp.join(name))?);}
   }
   let index:art::scene::Manifest=super::project::cooked(temp,"scenery.json")?;
   let conventional=crate::importers::clusters_warning(p,&files)?;
   let unlit=crate::baked_light::warning(p,project_dir)?;
   let layers=crate::browser_layers::warning(p,project_dir,files.iter().filter(|f|crate::browser_layers::wants(f.0)).map(|(name,data)|(name.as_str(),data)))?;
   if !index.materials.is_empty(){
      files.insert("materials/coarse.mat".into(),fs::read(temp.join("materials/coarse.mat"))?);
      for layer in &index.materials{for name in layer.streamed_files(){
         files.insert(name.clone(),fs::read(local(temp,&name)?)?);
      }}
   }
   if !p.ui.is_null(){
       let packed=crate::ui::cook(p,project_dir)?;
       crowded=crate::ui::density::check(p,&packed);
       files.insert("interface.pui".into(),packed);
       if p.ui["fonts"].get("system").is_none(){
           files.insert("ubuntu-font-license.txt".into(),include_bytes!("../../../licenses/ubuntu-font.txt").to_vec());
       }
       if p.ui["fonts"].as_object().is_some_and(|styles|styles.values().any(|s|s=="builtin:mono")){
          files.insert("hack-font-license.txt".into(),include_bytes!("../../../licenses/hack-font.txt").to_vec());
       }
   }
   let credit=super::provenance::credit_text(p);
   for (name,asset) in &p.assets{
       if super::assets::users(p,name).is_empty(){continue}
       if asset.format=="wav"{files.insert(format!("audio/{name}.wav"),super::assets::bytes(project_dir,asset)?);}
   }
   let audio=crate::audio::preflight_with_budget(&audio,&files,p.budgets().assets)?;
   if !credit.is_empty(){files.insert("credits.txt".into(),credit.into_bytes());}
   for page in index.page_names(){
      let name=format!("scenery/{page}.mesh");
      let page=take(&name)?;
      files.insert(name,page);
   }

   let list:Vec<_>=files.iter().collect();
   let digests=each(&list,|(_,data)|Ok(*blake3::hash(data).as_bytes()))?;
   let id=identity(&template,options.originals,list.iter().map(|(name,_)|name.as_str()).zip(digests.iter().copied()));
   *steps.parts.lock().expect("parts of a build")=Some(crate::live::Parts{coarse:!index.traced.coarse.is_empty(),digests});
   let folder=format!("app-{id}");
   fs::create_dir_all(dest)?;
   let marker=local(dest,"manifest.json")?;
   let entry=local(dest,"index.html")?;
   if fs::read_dir(dest)?.next().is_some(){
       let old:Value=super::project::json_file(&marker).context("target is not an engine export")?;
       ensure!(old["kind"]=="local-webgpu"&&old["project"]==p.game.id,"unrelated output directory");
       if entry.is_file(){ensure!(sha(&fs::read(&entry)?)==old["entry"]["sha256"],"index.html changed outside the build, export to a fresh path")}
   }
   let mut catalog=BTreeMap::new();let mut initial_bytes=0;let mut deferred_bytes=0;let mut savings=0;let mut direct_savings=0;let mut compressed_only_files=0u64;
   let startup=|name:&str|name!=NOTICES&&name!="background.sky"&&!(planar&&(name=="scenery.json"||name=="world.sky"||name.starts_with("scenery/")||name.starts_with("materials/")))&&(!name.starts_with("scenery/")||name.starts_with("scenery/foundation"))&&(!name.starts_with("materials/")||name=="materials/coarse.mat")&&!name.starts_with("audio/")&&!name.starts_with("levels/")&&!name.starts_with("stream/");
   let adopted=reuse.adopt(dest,&folder,&list,startup)?;
   // What the earlier build has and could not lend is tried once more, one by one.
   // The rest is made on all threads and reaches the drive together.
   let left:Vec<_>=files.iter().filter(|(name,_)|!adopted.contains_key(*name)).collect();
   let same=each(&left,|(name,data)|Ok(reuse.lends(name,data,startup(name))))?;
   let (lent,fresh):(Vec<_>,Vec<_>)=left.into_iter().zip(same).partition(|(_,same)|*same);
   let (lent,fresh)=[lent,fresh].map(|l|l.into_iter().map(|(file,_)|file).collect::<Vec<_>>()).into();
   steps.pack(fresh.len());
   let made=each(&fresh,|(name,data)|{
      let relative=format!("{folder}/{name}");
      let item=emit_by(dest,&relative,data,startup(name),options,sealed_later)?;
      steps.packed();
      Ok(item)
   })?;
   if let Some(path)=made.last().and_then(|item|item["path"].as_str()){
      let only=if made.last().is_some_and(|item|item["brotli"]["only"]==1){".br"}else{""};
      settle(&local(dest,&format!("{path}{only}"))?)?;
   }
   let mut items:Vec<_>=fresh.into_iter().map(|(name,_)|name).zip(made).collect();
   for (name,data) in lent{
      items.push((name,reuse.emit(dest,name,&format!("{folder}/{name}"),data,startup(name))?));
   }
   items.extend(files.keys().filter_map(|name|Some((name,adopted.get(name)?.clone()))));
   for (name,item) in items{
      if item["brotli"]["only"]==1{compressed_only_files+=1;}
      let bytes=item["transfer"].as_u64().unwrap_or(0);
      if startup(name){
         initial_bytes+=bytes;
         if let Some(br)=item["brotli"]["bytes"].as_u64(){
             savings+=bytes.saturating_sub(br);
             if item["brotli"]["direct"]==1{direct_savings+=bytes.saturating_sub(br);}
         }
      }else{deferred_bytes+=bytes}
      catalog.insert(name,item);
   }
   let html=page(&template,&id,p);
   let initial=html.as_bytes();
   let compressed=gz(initial)?;
   initial_bytes+=compressed.len()as u64;
   let entry=json!({"path":"index.html","bytes":initial.len(),"transfer":compressed.len(),"gzipSha256":sha(&compressed),"sha256":sha(initial),"type":mime("index.html")});
   let mut manifest=json!({"kind":"local-webgpu","schema":1,"wire":WIRE_FORMAT,"build":id,"project":p.game.id,"version":crate::VERSION,
       "target":p.budgets().target.as_str(),"renderer":if planar{"planar"}else{"spatial"},"entry":entry,"files":catalog,"presentation":p.ui["presentation"],"entities":scene["entities"],"gameplay":scene["module"],"scene":scene["world"]});
   // The players hold cue, music and ambient files to the limits checked here.
   if audio["files"].as_array().is_some_and(|f|!f.is_empty()){manifest["audioLimits"]=audio["limits"].clone();}
   let data=serde_json::to_vec(&manifest)?;
   initial_bytes+=gz(&data)?.len()as u64;
   let preferred=initial_bytes-savings;
   let discovery_opts=ExportOptions{compressed_only:false,max_file_bytes:options.max_file_bytes,..Default::default()};
   // All immutable files are materialized before the two discovery documents are replaced.
   emit_with_options(dest,&format!("{folder}/manifest.json"),&data,true,discovery_opts)?;
   emit_with_options(dest,"manifest.json",&data,true,discovery_opts)?;
   emit_with_options(dest,"index.html",initial,true,discovery_opts)?;
   verify(dest)?;
   let mut out=json!({"build":id,"reuse":reuse.summary(),"initialGzipBytes":initial_bytes,"deferredGzipBytes":deferred_bytes,"files":files.len()+3,
       "initialTransferBytes":preferred,"initialDirectBytes":initial_bytes-direct_savings,"standardTarget":preferred<=8_000_000,"compactTarget":preferred<=6_000_000,"audio":audio,"entities":scene["entities"],"scene":scene["world"],"entry":"index.html"});
   if options.active(){
       out["compressedOnlyFiles"]=json!(compressed_only_files);
       if let Some(limit)=options.max_file_bytes{out["maxFileBytes"]=json!(limit);}
   }
   let warnings=crowded.map(|report|report.warning()).into_iter().chain(layers).chain(conventional).chain(unlit).collect::<Vec<_>>();
   if !warnings.is_empty(){out["warnings"]=json!(warnings);}
   Ok(out)
}
pub fn copy_export_with_options(src:&Path,dest:&Path,options:ExportOptions)->Result<(Value,u64)>{
   options.validate()?;
   let mut manifest:Value=super::project::json_file(local(src,"manifest.json")?)?;
   ensure!(manifest["kind"]=="local-webgpu","unrecognized export");
   let build=manifest["build"].as_str().context("missing build id")?.to_owned();
   let folder=format!("app-{build}");
   let files=manifest["files"].as_object_mut().context("missing asset list")?;
   let mut compressed_only_files=0u64;
   for item in files.values_mut(){
       let path=item["path"].as_str().context("missing asset path")?.to_owned();
       let startup=item["startup"]==true;
       let data=read_logical(src,&path,Some(item))?;
       let can_only=wire::standalone(&path,data.len());
       let already_only=item["brotli"]["only"]==1;
       let over_limit=options.max_file_bytes.is_some_and(|max|
           data.len() as u64>max||item["transfer"].as_u64().unwrap_or(0)>max
       );
       if (already_only||options.compressed_only||over_limit)&&can_only{
           let stream=if item["brotli"]["direct"]==1{
               fs::read(local(src,&format!("{path}.br"))?)?
           }else{
               wire::stream(&path,&data)?
           };
           if already_only||stream.len()<data.len(){
               *item=emit_compressed_only(dest,&path,&data,&stream,startup,options.max_file_bytes,|path,data|atomic(path,data))?;
               compressed_only_files+=1;
               continue;
           }
       }
       let mut variants=vec![path.clone(),format!("{path}.gz")];
       if item.get("brotli").is_some(){variants.push(format!("{path}.br"));}
       for file in variants{
           let from=local(src,&file)?;
           check_limit(&file,fs::metadata(&from)?.len() as usize,options.max_file_bytes)?;
           let to=local(dest,&file)?;
           fs::create_dir_all(to.parent().context("missing parent")?)?;
           fs::copy(from,to)?;
       }
   }
   let entry_path=manifest["entry"]["path"].as_str().context("missing entry path")?.to_owned();
   for file in [entry_path.clone(),format!("{entry_path}.gz")]{
       let from=local(src,&file)?;
       check_limit(&file,fs::metadata(&from)?.len() as usize,options.max_file_bytes)?;
       let to=local(dest,&file)?;
       fs::create_dir_all(to.parent().context("missing parent")?)?;
       fs::copy(from,to)?;
   }
   let data=serde_json::to_vec(&manifest)?;
   let discovery_opts=ExportOptions{compressed_only:false,max_file_bytes:options.max_file_bytes,..Default::default()};
   emit_with_options(dest,&format!("{folder}/manifest.json"),&data,true,discovery_opts)?;
   emit_with_options(dest,"manifest.json",&data,true,discovery_opts)?;
   Ok((verify(dest)?,compressed_only_files))
}
pub fn verify(dest:&Path)->Result<Value>{
    verify_layout(dest,None,true,None)
}
/// The same without the gzip and Brotli copies, for a reader of the originals alone. Unpacking
/// the copies again takes most of the time of `verify`.
pub fn verify_originals(dest:&Path)->Result<Value>{
    verify_layout(dest,None,false,None)
}
/// `verify` for a build that takes the place of one whose files were all checked. It reads what
/// differs from `checked`, the manifest of that one. A file with the same digest only has to be
/// there in its full length, so whoever loads such a file checks it as well.
pub fn verify_beside(dest:&Path,checked:&Value)->Result<Value>{
    verify_layout(dest,None,true,Some(checked))
}
/// The explicit export opt-in for the presentation-only debug draw pass.
pub fn debug_draw_requested(args:&Value)->Result<bool>{
    match args.get("debugDraw"){
        None|Some(Value::Null)=>Ok(false),
        Some(v)=>v.as_bool().context("expected boolean debugDraw"),
    }
}
/// Mark a finished export so its player turns the debug draw pass on.
/// Only the two manifest copies change. Game files and the build ID stay the same.
pub fn mark_debug_draw(dest:&Path,max_file_bytes:Option<u64>)->Result<Value>{
   let mut manifest:Value=super::project::json_file(local(dest,"manifest.json")?)?;
   ensure!(manifest["kind"]=="local-webgpu","unrecognized export");
   let folder=format!("app-{}",manifest["build"].as_str().context("missing build id")?);
   manifest["debugDraw"]=json!(true);
   let data=serde_json::to_vec(&manifest)?;
   let discovery_opts=ExportOptions{compressed_only:false,max_file_bytes,..Default::default()};
   emit_with_options(dest,&format!("{folder}/manifest.json"),&data,true,discovery_opts)?;
   emit_with_options(dest,"manifest.json",&data,true,discovery_opts)?;
   verify(dest)
}

/// Static hosts may omit negotiated gzip sidecars. Every declared original
/// and Brotli file remains mandatory. Never use this for sealing or serving.
pub fn verify_hosted(dest: &Path, options: ExportOptions) -> Result<Value> {
    options.validate()?;
    verify_layout(dest, Some(options), true, None)
}

#[derive(Default)]
struct Distribution {
    files: usize,
    largest: usize,
    omitted_gzip: usize,
    compressed_only: usize,
    limit: Option<u64>,
}
impl Distribution {
    fn merge(&mut self, part: Self) {
        self.files += part.files;
        self.largest = self.largest.max(part.largest);
        self.omitted_gzip += part.omitted_gzip;
        self.compressed_only += part.compressed_only;
    }
    fn record(&mut self, name: &str, bytes: usize) -> Result<()> {
        check_limit(name, bytes, self.limit)?;
        self.files += 1;
        self.largest = self.largest.max(bytes);
        Ok(())
    }
    fn gzip(&mut self, dest: &Path, name: &str, source: &[u8], digest: Option<&str>,
            allow_missing: bool) -> Result<Option<u64>> {
        let file = format!("{name}.gz");
        if allow_missing && !local(dest, &file)?.try_exists()? {
            self.omitted_gzip += 1;
            return Ok(None);
        }
        let size = check_copy(dest, name, source, digest)
            .with_context(|| format!("cannot verify {file}"))?;
        self.record(&file, size as usize)?;
        Ok(Some(size))
    }
}
fn verify_layout(dest:&Path, hosted:Option<ExportOptions>, copies:bool, checked:Option<&Value>)->Result<Value>{
   let mut layout=Distribution{limit:hosted.and_then(|o|o.max_file_bytes),..Default::default()};
   let manifest:Value=super::project::json_file(local(dest,"manifest.json")?)?;
   ensure!(manifest["kind"]=="local-webgpu","unrecognized export");
   let entries=manifest["files"].as_object().context("missing asset list")?;
   let build=manifest["build"].as_str().context("missing build id")?;
   ensure!(build.len()==20&&build.bytes().all(|c|c.is_ascii_hexdigit()),"bad build ID");
   let folder=format!("app-{build}");
   let desktop=manifest["target"]=="native";
   ensure!(manifest["entry"]["path"]=="index.html","invalid entry");
   let bytes=fs::read(local(dest,"manifest.json")?)?;
   ensure!(fs::read(local(dest,&format!("{folder}/manifest.json"))?)?==bytes,"inconsistent manifests");
   for name in ["manifest.json".into(),format!("{folder}/manifest.json")]{
       layout.record(&name,bytes.len())?;
       if copies{layout.gzip(dest,&name,&bytes,None,hosted.is_some())?;}
   }
   for (name,item) in entries{
       ensure!(item["path"]==format!("{folder}/{name}")&&item["type"]==mime(name),"unexpected manifest path or type");
   }
   for required in ["main.mjs","runtime.mjs","player.js","player_bg.wasm","world.json","orders.psbc","scenery.json","scenery/foundation.mesh"]{
      ensure!(entries.contains_key(required),"build is missing {required}")
   }
   let scenery=read_logical(&local(dest,&folder)?,"scenery.json",entries.get("scenery.json"))?;
   for part in art::scene::Manifest::parts(&scenery).unwrap_or_default(){
      let file=format!("scenery/{}.mesh",part.name);
      ensure!(entries.contains_key(&file),"build is missing {file} with the geometry of {}",part.models.join(", "));
   }
   if entries.values().any(|item|item["brotli"]["only"]==1){
      ensure!(entries.contains_key("transfer.mjs"),"compressed-only export requires transfer.mjs");
   }
   // Existing self-contained adapters remain valid. The compiled adapter
   // always needs a bounded, directly readable and pinned bootstrap image.
   let runtime = read_logical(&local(dest,&folder)?,"runtime.mjs",entries.get("runtime.mjs"))?;
   if client_abi::needs_transfer(&runtime)||entries.contains_key("transfer.wasm"){
       ensure!(entries.contains_key("transfer.mjs"),"missing transfer.mjs");
       let binding=read_logical(&local(dest,&folder)?,"transfer.mjs",entries.get("transfer.mjs"))?;
       ensure!(client_abi::needs_transfer(&binding),"incompatible transfer.mjs");
       let pin=entries.get("transfer.wasm").context("missing transfer.wasm")?;
       ensure!(pin["brotli"]["direct"]!=1&&pin["brotli"]["only"]!=1,"transfer.wasm must bootstrap without a decoder");
       let reader=transfer_reader(&local(dest,&format!("{folder}/transfer.wasm"))?)?;
       ensure!(pin["bytes"]==reader.len() as u64&&pin["sha256"]==sha(&reader),"invalid transfer.wasm pin");
   }
   crate::levels::verify(&local(dest,&folder)?,entries)?;
   let notice_path=format!("{folder}/{NOTICES}");
   let listed:Vec<_>=entries.values().chain([&manifest["entry"]]).collect();
   for part in each(&listed,|item|{
       let mut layout=Distribution{limit:layout.limit,..Default::default()};
       let name=item["path"].as_str().context("manifest path")?;
       let only=item["brotli"]["only"]==1;
       if only{
           ensure!(name!="index.html"&&name!=notice_path,"unsupported compressed-only file: {name}");
           let br=item.get("brotli").context("missing brotli metadata")?;
           ensure!(br["direct"]==1,"compressed-only file requires direct transfer: {name}");
           ensure!(item.get("gzipSha256").is_none(),"unexpected gzip digest on compressed-only file: {name}");
           let expected_bytes=item["bytes"].as_u64().context("missing bytes")?;
           ensure!(wire::standalone(name,expected_bytes as usize),"unsupported compressed-only file: {name}");
           ensure!(!local(dest,name)?.exists()&&!local(dest,&format!("{name}.gz"))?.exists(),
               "unexpected uncompressed copy for compressed-only file: {name}");
           let data=fs::read(local(dest,&format!("{name}.br"))?)
               .with_context(||format!("cannot read build file {name}.br"))?;
           layout.record(&format!("{name}.br"),data.len())?;
           layout.compressed_only+=1;
           ensure!(br["bytes"]==data.len() as u64 && br["sha256"]==sha(&data) && item["transfer"]==br["bytes"],
               "Brotli digest mismatch: {name}");
           let decoded=decode_brotli(&data,expected_bytes,name)?;
           ensure!(item["sha256"]==sha(&decoded),"Brotli source mismatch: {name}");
           return Ok(layout);
       }
       ensure!(item["brotli"].get("only").is_none(),"invalid compressed-only flag: {name}");
       let same=checked.zip(name.strip_prefix(&folder).and_then(|n|n.strip_prefix('/')))
           .map(|(old,short)|&old["files"][short]).is_some_and(|old|old["sha256"].is_string()&&old["sha256"]==item["sha256"]&&old["bytes"]==item["bytes"]);
       if same{
           let found=fs::symlink_metadata(dest.join(name)).with_context(||format!("cannot read build file {name}"))?;
           ensure!(found.is_file()&&item["bytes"]==found.len(),"digest mismatch: {name}");
           return Ok(layout);
       }
       let path=local(dest,name)?;
       let original=fs::read(&path).with_context(||format!("cannot read build file {name}"))?;
       layout.record(name,original.len())?;
       ensure!(item["sha256"]==sha(&original)&&item["bytes"]==original.len() as u64,"digest mismatch: {name}");
       if name==notice_path{
           require_notices(&manifest)?;
           check_notices(&original)?;
       }else if name=="index.html"{
           check_notice_link(std::str::from_utf8(&original)?,&folder,entries.contains_key(NOTICES))?;
       }
       if !copies{return Ok(layout);}
       let gzip=item["gzipSha256"].as_str();
       if gzip.is_none()&&desktop&&name!="index.html"{
           ensure!(item["transfer"]==item["bytes"]&&item.get("brotli").is_none(),"unexpected compressed copy: {name}");
           return Ok(layout);
       }
       ensure!(!wire::needs_gzip_digest(&manifest["wire"])||gzip.is_some(),"missing gzip digest: {name}");
       let transfer=item["transfer"].as_u64().filter(|&n|n>0)
           .with_context(||format!("invalid transfer size: {name}"))?;
       if let Some(size)=layout.gzip(dest,name,&original,gzip,hosted.is_some())?{
           ensure!(transfer==size,"transfer size mismatch: {name}");
       }else if let Some(hash)=gzip{
           ensure!(hash.len()==64&&hash.bytes().all(|b|b.is_ascii_hexdigit()),"invalid gzip digest: {name}");
       }
       if let Some(br)=item.get("brotli"){
           let data=fs::read(local(dest,&format!("{name}.br"))?)
               .with_context(||format!("cannot read build file {name}.br"))?;
           layout.record(&format!("{name}.br"),data.len())?;
           ensure!(br["bytes"]==data.len()as u64 && br["sha256"]==sha(&data),"Brotli digest mismatch: {name}");
           let decoded=decode_brotli(&data,original.len() as u64,name)?;
           ensure!(decoded==original,"Brotli source mismatch: {name}");
           let direct=item["startup"]==true&&wire::direct_for(&manifest["wire"],name,
               original.len(),transfer as usize,data.len());
           ensure!(if direct{br["direct"]==1}else{br.get("direct").is_none()},"invalid direct transfer: {name}");
       }
       Ok(layout)
   })?{layout.merge(part);}
   let mut proof=json!({"build":manifest["build"],"verified":entries.len()+3,"manifestSha256":sha(&bytes)});
   if hosted.is_some(){
       proof["hosted"]=json!({"verifiedFiles":layout.files,"largestFileBytes":layout.largest,
           "omittedGzip":layout.omitted_gzip,"compressedOnlyFiles":layout.compressed_only,
           "maxFileBytes":layout.limit});
   }
   Ok(proof)
}
fn check_copy(dest:&Path,name:&str,source:&[u8],expected:Option<&str>)->Result<u64>{
    let zipped=fs::read(local(dest,&format!("{name}.gz"))?)?;
    ensure!(expected.is_none_or(|hash|hash==sha(&zipped)),"gzip digest mismatch: {name}");
    let decoder=flate2::read::MultiGzDecoder::new(zipped.as_slice());
    let mut extracted=vec![];
    decoder.take(source.len() as u64 + 1).read_to_end(&mut extracted)?;
    ensure!(extracted==source,"compressed digest mismatch: {name}");Ok(zipped.len() as u64)
}
pub fn release_files(dir:&Path)->Result<Vec<Value>>{
    let manifest:Value=super::project::json_file(local(dir,"manifest.json")?)?;
    let mut files=manifest["files"].as_object().context("missing files")?.values().cloned().collect::<Vec<_>>();
    for path in ["manifest.json".to_string(),format!("app-{}/manifest.json",manifest["build"].as_str().context("missing ID")?)]{
       let data=fs::read(local(dir,&path)?)?;
       files.push(json!({"path":path,"type":mime(&path),"sha256":sha(&data),"bytes":data.len(),
          "transfer":fs::metadata(local(dir,&format!("{path}.gz"))?)?.len()}));
    }
    files.push(manifest["entry"].clone());
    Ok(files)
}
/// The desktop player's licence notices, written beside it by `scripts/native.sh`.
pub const NATIVE_NOTICES:&str="NATIVE-THIRD-PARTY-NOTICES.txt";
/// Page shell files. A native export leaves them out.
fn browser_only(name:&str)->bool{
    matches!(name.rsplit('.').next().unwrap_or(""),"mjs"|"js"|"wasm"|"css"|"svg"|"html"|"woff2")
}
/// What a native export adds to the sealed build.
#[derive(Default)]
pub struct NativeOptions{
    /// The project folder, which holds the icon.
    pub root:PathBuf,
    /// A PNG in the project, instead of the one in `game.release`. Without
    /// either the player shows the PsychoEngine seal.
    pub icon:Option<String>,
    /// A macOS application bundle around the player.
    pub app:bool,
}
impl NativeOptions{
    /// The game's own icon. A project can check it before a long build.
    pub fn picture(&self,release:Option<&Release>)->Result<Option<::image::RgbaImage>>{
        let named=release.and_then(|r|r.icon.as_deref());
        let Some((path,from))=self.icon.as_deref().map(|p|(p,"")).or(named.map(|p|(p," from game.release.icon"))) else{return Ok(None)};
        let bytes=fs::read(local(&self.root,path)?).with_context(||format!("cannot read the icon {path}{from}"))?;
        icon_image(&bytes).with_context(||format!("cannot use the icon {path}{from}")).map(Some)
    }
}
/// The seal the player falls back to, also used for an application bundle.
const SEAL:&[u8]=include_bytes!("../../../assets/favicons/icon-512.png");
/// Where a native export keeps the game's icon, beside the cooked files.
pub const NATIVE_ICON:&str="desktop/icon.png";
/// A game icon as a square RGBA image of at most 1024 pixels. A wide or tall
/// image is centred on a transparent square.
fn icon_image(bytes:&[u8])->Result<::image::RgbaImage>{
    let decoded=crate::image::Image::decode(bytes).context("the icon must be a PNG")?;
    ensure!(decoded.w.min(decoded.h)>=16,"the icon must be at least 16 pixels on a side. It is {} by {}",decoded.w,decoded.h);
    ensure!(decoded.pixels.iter().any(|p|p[3]>0),"every pixel of the icon is transparent");
    let raw=decoded.pixels.concat();
    let source=::image::RgbaImage::from_raw(decoded.w,decoded.h,raw).context("invalid icon")?;
    let side=decoded.w.max(decoded.h);
    let mut square=::image::RgbaImage::new(side,side);
    ::image::imageops::overlay(&mut square,&source,((side-decoded.w)/2) as i64,((side-decoded.h)/2) as i64);
    Ok(if side>1024{scaled(&square,1024)}else{square})
}
/// A square icon at another size. Clear pixels hold a colour too, mostly black.
/// Each colour counts by its alpha, so that none of it reaches the visible edge.
pub(crate) fn scaled(image:&::image::RgbaImage,side:u32)->::image::RgbaImage{
    use ::image::{Rgba,imageops};
    let mut wide=::image::Rgba32FImage::new(image.width(),image.height());
    for (to,from) in wide.pixels_mut().zip(image.pixels()){
        let [r,g,b,a]=from.0.map(|v|v as f32/255.);
        *to=Rgba([r*a,g*a,b*a,a]);
    }
    let small=imageops::resize(&wide,side,side,imageops::FilterType::Lanczos3);
    ::image::RgbaImage::from_fn(side,side,|x,y|{
        let [r,g,b,a]=small.get_pixel(x,y).0;
        let byte=|v:f32|(v.clamp(0.,1.)*255.).round() as u8;
        if a<=0.{Rgba([0;4])}else{Rgba([byte(r/a),byte(g/a),byte(b/a),byte(a)])}
    })
}
pub(crate) fn png_bytes(image:&::image::RgbaImage)->Result<Vec<u8>>{
    use ::image::ImageEncoder;
    let mut out=vec![];
    ::image::codecs::png::PngEncoder::new(&mut out).write_image(image.as_raw(),image.width(),image.height(),::image::ExtendedColorType::Rgba8)?;
    Ok(out)
}
/// macOS draws icon artwork in 824 of 1024 pixels with a clear margin. An
/// icon whose outer band is not transparent is centred on that grid.
fn apple_grid(image:&::image::RgbaImage)->::image::RgbaImage{
    let side=image.width();
    let band=((side as f64*100./1024.*0.8).floor() as u32).max(1);
    let inner=|v:u32|v>=band&&v<side-band;
    if image.enumerate_pixels().all(|(x,y,p)|inner(x)&&inner(y)||p[3]==0){return image.clone()}
    let canvas=(side as f64*1024./824.).round() as u32;
    let mut out=::image::RgbaImage::new(canvas,canvas);
    ::image::imageops::overlay(&mut out,image,((canvas-side)/2) as i64,((canvas-side)/2) as i64);
    out
}
/// A macOS icon family. Each member is a PNG, which macOS has read since 10.7.
fn icns(image:&::image::RgbaImage)->Result<Vec<u8>>{
    let image=&apple_grid(image);
    let mut body=vec![];
    // The members iconutil writes: 16 to 512 points at one and two pixels per point.
    for (kind,side) in [(b"icp4",16),(b"ic11",32),(b"icp5",32),(b"ic12",64),(b"ic07",128),(b"ic13",256),(b"ic08",256),(b"ic14",512),(b"ic09",512),(b"ic10",1024)]{
        let png=png_bytes(&scaled(image,side))?;
        body.extend_from_slice(kind);
        body.extend_from_slice(&(png.len() as u32+8).to_be_bytes());
        body.extend_from_slice(&png);
    }
    let mut out=b"icns".to_vec();
    out.extend_from_slice(&(body.len() as u32+8).to_be_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}
fn plist(name:&str,id:&str,executable:&str,version:&str,copyright:Option<&str>)->String{
    let x=|s:&str|s.replace('&',"&amp;").replace('<',"&lt;").replace('>',"&gt;").replace('"',"&quot;");
    // macOS reads numbers only, so the label of a beta stays out.
    let version=version.split('-').next().unwrap_or_default();
    let version=if !version.is_empty()&&version.split('.').all(|p|!p.is_empty()&&p.bytes().all(|b|b.is_ascii_digit())){version}else{"1.0"};
    let copyright=copyright.map_or(String::new(),|c|format!("\n  <key>NSHumanReadableCopyright</key><string>{}</string>",x(c)));
    format!(r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleDisplayName</key><string>{name}</string>
  <key>CFBundleExecutable</key><string>{executable}</string>
  <key>CFBundleIconFile</key><string>icon.icns</string>
  <key>CFBundleIdentifier</key><string>games.psychoengine.{id}</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>{name}</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>{version}</string>
  <key>CFBundleVersion</key><string>{version}</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.games</string>
  <key>NSHighResolutionCapable</key><true/>{copyright}
</dict>
</plist>
"#,name=x(name),executable=x(executable),id=x(id))
}
/// Copy a sealed build's game files beside the desktop player and list them
/// in a manifest of their own. Each file keeps the digest of the web build.
/// With `app` the same layout goes inside `<id>.app/Contents` for macOS.
/// The content is the same for every platform. Only the program differs.
pub fn export_native(dir:&Path,dest:&Path,player:&Player,options:&NativeOptions)->Result<Value>{
    let top:Value=super::project::json_file(local(dir,"manifest.json")?)?;
    let app=format!("app-{}",top["build"].as_str().context("missing ID")?);
    let sealed:Value=super::project::json_file(local(dir,&format!("{app}/manifest.json"))?)?;
    // Desktop packaging only needs game settings. Let serde consume the
    // scene without constructing a second geometry tree.
    #[derive(serde::Deserialize)]
    struct WorldHeader { game: Value }
    let WorldHeader {game}=super::project::cooked_world(&local(dir,&app)?)?;
    ensure!(
        sealed["files"].get("interface.pui").is_some(),
        "a native export needs a game with an engine interface. The arcade page shell exists only in the browser"
    );
    let id=crate::error::id(sealed["project"].as_str().context("missing project ID")?)?.to_string();
    let target=player.target;
    let executable=target.executable(&id);
    ensure!(!options.app||target.os==Os::Macos,"an application bundle is for macOS. Export {target} without app");
    crate::desktop::check_host(target)?;
    if target.os==Os::Windows{
        crate::desktop::windows::check_names(sealed["files"].as_object().context("missing files")?.keys().map(String::as_str).filter(|n|!browser_only(n)))?;
    }
    let release:Option<Release>=serde_json::from_value(game["release"].clone())?;
    let release=release.unwrap_or_default();
    release.validate().map_err(|e|anyhow::anyhow!("game.release: {e}"))?;
    let icon=options.picture(Some(&release))?;
    // Everything the player reads sits in `content` beside it, or in
    // `Resources/content` of an application bundle, where it also looks.
    let bundle=options.app.then(||dest.join(format!("{id}.app/Contents")));
    let (content,programs)=match &bundle{
        Some(b)=>(b.join("Resources/content"),b.join("MacOS")),
        None=>(dest.join("content"),dest.to_path_buf()),
    };
    fs::create_dir_all(&programs)?;
    fs::create_dir_all(&content)?;
    let listed:Vec<_>=sealed["files"].as_object().context("missing files")?.iter().filter(|(name,_)|!browser_only(name)).collect();
    let mut files:serde_json::Map<_,_>=each(&listed,|(name,item)|{
        let only=item["brotli"]["only"]==1;
        let file=if only{format!("{name}.br")}else{name.to_string()};
        let to=local(&content,&file)?;
        fs::create_dir_all(to.parent().context("missing parent")?)?;
        // Where the disk can, the copy shares its blocks with the build. A large
        // level would take gigabytes otherwise.
        fs::copy(local(dir,&format!("{app}/{file}"))?,&to).with_context(||format!("missing sealed file {file}"))?;
        let expected=if only{&item["brotli"]["sha256"]}else{&item["sha256"]};
        ensure!(*expected==sha(&fs::read(&to)?),"sealed {name} differs from the build");
        let mut entry=json!({"path":name,"sha256":item["sha256"],"bytes":item["bytes"],"type":item["type"]});
        if only{entry["brotli"]=item["brotli"].clone()}
        Ok((name.to_string(),entry))
    })?.into_iter().collect();
    ensure!(files.contains_key("world.json")&&files.contains_key("orders.psbc"),"the build has no simulation");
    if let Some(icon)=&icon{
        ensure!(!files.contains_key(NATIVE_ICON),"the build already has a file named {NATIVE_ICON}");
        let png=png_bytes(icon)?;
        let to=local(&content,NATIVE_ICON)?;
        fs::create_dir_all(to.parent().context("missing parent")?)?;
        fs::write(to,&png)?;
        files.insert(NATIVE_ICON.into(),json!({"path":NATIVE_ICON,"sha256":sha(&png),"bytes":png.len(),"type":"image/png"}));
    }
    let mut manifest=json!({"kind":"local-native","schema":1,"source":sha(&fs::read(local(dir,"manifest.json")?)?),"files":files});
    if icon.is_some(){manifest["icon"]=json!(NATIVE_ICON)}
    for key in ["build","project","version","renderer","presentation","entities","gameplay","scene"]{manifest[key]=sealed[key].clone()}
    // The player holds its sounds to the numbers the project chose.
    for key in ["target","audioLimits"]{if let Some(value)=sealed.get(key){manifest[key]=value.clone()}}
    let text=serde_json::to_vec_pretty(&manifest)?;
    fs::write(content.join("manifest.json"),&text)?;
    let name=game["name"].as_str().filter(|n|!n.trim().is_empty()).unwrap_or(&id);
    // A game without a version of its own shows the engine's.
    let version=release.version.as_deref().or(sealed["version"].as_str()).unwrap_or_default();
    let copyright=release.copyright.as_deref();
    let mut warnings=player.warnings.clone();
    if let Some(i)=icon.as_ref().filter(|i|i.width()<256){
        warnings.push(format!("the icon is {} pixels wide, so it looks blurred where Windows and macOS show it large. Use a square of 1024 pixels",i.width()));
    }
    let used=if icon.is_some(){"game"}else{"default"};
    let image=match icon{Some(i)=>i,None=>icon_image(SEAL)?};
    let program=if target.os==Os::Windows{
        let brand=crate::desktop::windows::Brand{name,executable:&executable,version,company:release.company.as_deref(),copyright,icon:&image};
        Cow::Owned(crate::desktop::windows::branded(&player.bytes,&brand)?)
    }else{Cow::Borrowed(&player.bytes)};
    crate::desktop::write_program(&programs.join(&executable),&program)?;
    for (file,data) in &player.extras{fs::write(programs.join(file),data)?}
    fs::write(dest.join("THIRD-PARTY-NOTICES.txt"),&player.notices)?;
    let mut out=json!({"manifestSha256":sha(&text),"files":manifest["files"].as_object().map_or(0,|f|f.len()),
        "executable":executable,"playerSha256":sha(&program),"icon":used,"target":target.to_string()});
    if !player.extras.is_empty(){out["shaderCompiler"]=crate::desktop::describe(&player.extras)}
    if let Some(v)=&release.version{out["version"]=json!(v)}
    if let Some(b)=&bundle{
        fs::write(b.join("Resources/icon.icns"),icns(&image)?)?;
        fs::write(b.join("Resources/THIRD-PARTY-NOTICES.txt"),&player.notices)?;
        fs::write(b.join("Info.plist"),plist(name,&id,&executable,version,copyright))?;
        out["app"]=json!(format!("{id}.app"));
        out["executable"]=json!(format!("{id}.app/Contents/MacOS/{executable}"));
        warnings.extend(crate::desktop::seal(&dest.join(format!("{id}.app"))));
        out["playerSha256"]=json!(sha(&fs::read(programs.join(&executable))?));
    }
    if !warnings.is_empty(){out["warnings"]=json!(warnings)}
    Ok(out)
}
fn encoding(header:&str,has_br:bool)->&'static str{
   let quality=|key:&str|header.split(',').find_map(|entry|{
      let mut parts=entry.split(';');
      if !parts.next()?.trim().eq_ignore_ascii_case(key){return None}
      Some(parts.find_map(|part|part.trim().strip_prefix("q=").map(|v|v.parse::<f32>().unwrap_or(0.))).unwrap_or(1.))
   }).unwrap_or(0.);
   let br=quality("br");let gzip=quality("gzip");
   if has_br&&br>0.&&br>=gzip{"br"}else if gzip>0.{"gzip"}else{""}
}
pub fn serve(dir:&Path,port:u16)->Result<()>{
   use crate::collection::Encoding;
   let isolate=web_threads_enabled();
   let root=crate::project::canonical(dir)?;
   let (_,entries)=crate::collection::inspect(&root)?;
   let server=tiny_http::Server::http(("127.0.0.1",port)).map_err(|e|anyhow::anyhow!("{e}"))?;
   eprintln!("Serving game at http://{}/",server.server_addr());
   for req in server.incoming_requests(){
      let path=req.url().split('?').next().unwrap_or("/");
      let route=path.strip_prefix('/').unwrap_or(path);
      let index;
      let path=if route.is_empty()||route.ends_with('/'){
         index=format!("{route}index.html");index.as_str()
      }else{route};
      let allowed=entries.contains_key(path);
      if !allowed||!matches!(*req.method(),tiny_http::Method::Get|tiny_http::Method::Head){
         let _=req.respond(tiny_http::Response::empty(404));continue
      }
      let header=req.headers().iter().find(|h|h.field.equiv("Accept-Encoding")).map(|h|h.value.as_str()).unwrap_or("");
      let code=match entries[path]{
          Encoding::Plain=>"",
          Encoding::Gzip=>encoding(header,false),
          Encoding::Brotli=>encoding(header,true),
      };
      let file=local(&root,&format!("{path}{}",match code{"br"=>".br","gzip"=>".gz",_=>""}));
      let bytes=file.and_then(|p|if p.is_file(){Ok(fs::read(p)?)}else{bail!("missing")});
      let Ok(data)=bytes else{let _=req.respond(tiny_http::Response::empty(404));continue};
      let header=|name:&str,value:&str|tiny_http::Header::from_bytes(name.as_bytes(),value.as_bytes()).unwrap();
      let mut reply=tiny_http::Response::from_data(data)
         .with_header(header("Content-Type",mime(path)))
         .with_header(header("Cache-Control",if path.starts_with("app-")||path.contains("/app-"){"public, max-age=31536000, immutable"}else{"no-cache"}))
         .with_header(header("Vary","Accept-Encoding"))
         .with_header(header("Cross-Origin-Resource-Policy","same-origin"))
         .with_header(header("X-Content-Type-Options","nosniff"));
      if isolate{
         reply=reply.with_header(header("Cross-Origin-Opener-Policy","same-origin"))
                    .with_header(header("Cross-Origin-Embedder-Policy","require-corp"));
      }
      if !code.is_empty(){reply=reply.with_header(header("Content-Encoding",code))}
      let _=req.respond(reply);
   }
   Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_web_player_of_another_version_is_not_packed() {
        let mark = world::SCRIPT_MARK.as_bytes();
        let player = |mark: &[u8]| [b"\0asm data ".as_slice(), mark, b" more"].concat();
        super::runs(&player(mark)).unwrap();
        let none = "before players named the scripts";
        for (other, says) in [(b"pe-script-modules:0123456789abcdef".as_slice(), "different versions"), (b"".as_slice(), none)] {
            let told = super::runs(&player(other)).unwrap_err().to_string();
            assert!(told.contains(says) && told.contains("scripts/build.sh"), "{told}");
        }
    }
    #[test]
    fn work_on_many_files_keeps_their_order_and_reports_the_first_failure() {
        let items: Vec<usize> = (0..1000).collect();
        assert_eq!(each(&items, |&i| Ok(i * 2)).unwrap(), items.iter().map(|i| i * 2).collect::<Vec<_>>());
        for _ in 0..20 {
            let failed = each(&items, |&i| {
                if i == 300 { std::thread::sleep(std::time::Duration::from_millis(2)); }
                ensure!(i < 300 || i % 7 != 6, "item {i}");
                Ok(())
            });
            assert_eq!(failed.unwrap_err().to_string(), "item 300");
        }
        assert!(each(&items[..0], |_| Ok(())).unwrap().is_empty());
    }
    #[test]
    fn notice_links_match_the_sealed_manifest()->Result<()>{
        for html in [
            include_str!("../../../web/platform.html"),
            include_str!("../../../web/arcade.html"),
        ]{
            check_notice_link(html,"{{APP}}",true)?;
            assert!(check_notice_link(html,"{{APP}}",false).is_err());
            assert!(check_notice_link(html,"app-stale",true).is_err());
        }
        check_notice_link(include_str!("../../../web/network/index.html"),".",true)?;
        check_notice_link("<title>Legacy build</title>",".",false)?;
        assert!(check_notice_link("<title>Legacy build</title>",".",true).is_err());
        let mut manifest=json!({"files":{}});
        assert!(require_notices(&manifest).is_err());
        manifest["files"][NOTICES]=json!({"startup":true});
        assert!(require_notices(&manifest).is_err());
        manifest["files"][NOTICES]["startup"]=json!(false);
        require_notices(&manifest)?;
        assert!(check_notices(b" \n").is_err());
        assert!(check_notices(&[255]).is_err());
        Ok(())
    }
    #[test]
    fn delivery_negotiates_only_supported_encodings(){
        assert_eq!(encoding("gzip, deflate, br, zstd",true),"br");
        assert_eq!(encoding("gzip, deflate, br",false),"gzip");
        assert_eq!(encoding("gzip, br;q=0.1",true),"gzip");
        assert_eq!(encoding("gzip;q=0, br;q=0",true),"");
        assert_eq!(encoding("Br",true),"br");
        assert_eq!(encoding("deflate",true),"");
    }
    #[test]
    fn web_profiles_are_explicit_and_only_tighten() -> Result<()> {
        let command=crate::registry::get("export.web")?;
        command.validate(&json!({"session":"s","path":"dist/a","requestKey":"key","deliveryProfile":"static-25mib"}))?;
        assert_eq!(ExportOptions::from_args(&json!({}))?,ExportOptions::default());
        assert_eq!(ExportOptions::from_args(&json!({"deliveryProfile":"portable"}))?,ExportOptions::default());
        for mib in [10,25] {
            let mut args=json!({"deliveryProfile":format!("static-{mib}mib"),"compressedOnly":true});
            assert_eq!(ExportOptions::from_args(&args)?,ExportOptions{compressed_only:true,max_file_bytes:Some(mib<<20),..Default::default()});
            args["maxFileBytes"]=json!(4096);
            assert_eq!(ExportOptions::from_args(&args)?.max_file_bytes,Some(4096));
            args["maxFileBytes"]=json!((mib<<20)+1);
            assert!(ExportOptions::from_args(&args).is_err());
        }
        for bad in [json!({"deliveryProfile":"unknown"}),json!({"compressedOnly":"false"}),json!({"maxFileBytes":1023})] {
            assert!(ExportOptions::from_args(&bad).is_err());
        }
        Ok(())
    }
    /// The two ways to write leave the same files, also over ones of an export that broke off.
    #[test]
    fn files_that_reach_the_drive_together_are_the_same()->Result<()>{
        let root=std::env::temp_dir().join(format!("engine-together-{}",std::process::id()));
        let _guard=Staging(root.clone());
        let (one,many)=(root.join("one"),root.join("many"));
        let data=(0..90_000).map(|i|((i*17+i/31)%93) as u8).collect::<Vec<_>>();
        fs::create_dir_all(&one)?;
        fs::create_dir_all(many.join("app/scenery"))?;
        fs::write(many.join("app/scenery/a.mesh"),b"broken off")?;
        for (startup,compressed_only) in [(true,false),(false,false),(false,true)]{
            let options=ExportOptions{compressed_only,..Default::default()};
            let a=emit_with_options(&one,"app/scenery/a.mesh",&data,startup,options)?;
            assert_eq!(a,emit_by(&many,"app/scenery/a.mesh",&data,startup,options,sealed_later)?);
            for suffix in ["",".gz",".br"]{
                let read=|dir:&Path|fs::read(dir.join(format!("app/scenery/a.mesh{suffix}"))).ok();
                assert_eq!(read(&one),read(&many),"{suffix}");
            }
        }
        Ok(())
    }
    #[test]
    fn a_desktop_export_keeps_the_projects_target_and_audio_limits()->Result<()>{
        let dir=std::env::temp_dir().join(format!("engine-desktop-limits-{}-{}",std::process::id(),crate::store::now()));
        let _guard=Staging(dir.clone());
        let (from,to)=(dir.join("web"),dir.join("desktop"));
        fs::create_dir_all(&from)?;
        let build="0123456789abcdef0123";
        let folder=format!("app-{build}");
        let mut files=BTreeMap::new();
        for (key,data) in [("world.json",&br#"{"game":{"name":"Quarry"},"scene":{"entities":[]}}"#[..]),("orders.psbc",b"psbc"),("interface.pui",b"pui")]{
            files.insert(key,emit(&from,&format!("{folder}/{key}"),data,true)?);
        }
        let limits=json!({"files":3,"fileBytes":4096,"decodedBytes":8192,"seconds":2,"streamFileBytes":4096,"streamBytes":8192});
        let mut manifest=json!({"build":build,"project":"quarry","version":crate::VERSION,"renderer":"spatial","files":files,
            "target":"native","audioLimits":limits});
        let player=Player{target:crate::desktop::Target::host(),bytes:std::fs::read(std::env::current_exe()?)?,notices:b"notices".to_vec(),extras:vec![],warnings:vec![]};
        for silent in [false,true]{
            if silent{manifest.as_object_mut().unwrap().remove("audioLimits");}
            let bytes=serde_json::to_vec(&manifest)?;
            fs::write(from.join("manifest.json"),&bytes)?;
            fs::write(from.join(&folder).join("manifest.json"),&bytes)?;
            let dest=to.join(silent.to_string());
            fs::create_dir_all(&dest)?;
            export_native(&from,&dest,&player,&NativeOptions::default())?;
            let made:Value=crate::project::json_file(dest.join("content/manifest.json"))?;
            assert_eq!(made["target"],"native");
            assert_eq!(made.get("audioLimits"),(!silent).then_some(&limits));
        }
        Ok(())
    }
    #[test]
    fn a_desktop_export_takes_its_details_and_icon_from_the_project()->Result<()>{
        let dir=std::env::temp_dir().join(format!("engine-desktop-release-{}-{}",std::process::id(),crate::store::now()));
        let _guard=Staging(dir.clone());
        fs::create_dir_all(dir.join("assets"))?;
        let picture=|name:&str,w:u32,h:u32,colour:[u8;4]|fs::write(dir.join("assets").join(name),png_bytes(&::image::RgbaImage::from_pixel(w,h,::image::Rgba(colour)))?).map_err(anyhow::Error::from);
        picture("red.png",300,300,[255,0,0,255])?;
        picture("blue.png",64,64,[0,0,255,255])?;
        picture("tiny.png",300,8,[255;4])?;
        picture("clear.png",64,64,[9,9,9,0])?;
        fs::write(dir.join("assets/photo.png"),b"\xff\xd8\xff\xe0 a JPEG")?;
        let player=Player{target:crate::desktop::Target::host(),bytes:std::fs::read(std::env::current_exe()?)?,notices:b"notices".to_vec(),extras:vec![],warnings:vec![]};
        let made=std::cell::Cell::new(0);
        let export=|release:Value,icon:Option<&str>|->Result<(PathBuf,Value)>{
            made.set(made.get()+1);
            let (from,dest)=(dir.join(format!("web{}",made.get())),dir.join(format!("desktop{}",made.get())));
            let build="0123456789abcdef0123";
            let folder=format!("app-{build}");
            let world=serde_json::to_vec(&json!({"game":{"name":"Quarry","release":release},"scene":{"entities":[]}}))?;
            let mut files=BTreeMap::new();
            fs::create_dir_all(&from)?;
            for (key,data) in [("world.json",&world[..]),("orders.psbc",b"psbc"),("interface.pui",b"pui")]{
                files.insert(key,emit(&from,&format!("{folder}/{key}"),data,true)?);
            }
            let bytes=serde_json::to_vec(&json!({"build":build,"project":"quarry","version":crate::VERSION,"renderer":"spatial","files":files}))?;
            fs::write(from.join("manifest.json"),&bytes)?;
            fs::write(from.join(&folder).join("manifest.json"),&bytes)?;
            fs::create_dir_all(&dest)?;
            let options=NativeOptions{root:dir.clone(),icon:icon.map(str::to_string),app:false};
            let out=export_native(&from,&dest,&player,&options)?;
            Ok((dest,out))
        };
        let colour=|dest:&Path|->Result<[u8;4]>{Ok(crate::image::Image::decode(&fs::read(dest.join("content").join(NATIVE_ICON))?)?.pixels[0])};
        let details=json!({"version":"3.1.4-beta.2","company":"Two Lamps","copyright":"© 2026 Two Lamps","icon":"assets/red.png"});
        let (dest,out)=export(details.clone(),None)?;
        assert_eq!((out["version"].as_str(),out["icon"].as_str(),out.get("warnings")),(Some("3.1.4-beta.2"),Some("game"),None));
        assert_eq!(colour(&dest)?,[255,0,0,255]);
        if cfg!(windows){
            let program=fs::read(dest.join(out["executable"].as_str().unwrap()))?;
            for text in ["CompanyName","Two Lamps","© 2026 Two Lamps","3.1.4-beta.2"]{
                let text:Vec<u8>=text.encode_utf16().flat_map(u16::to_le_bytes).collect();
                // The test program holds this text as UTF-8 only.
                assert!(program.windows(text.len()).any(|w|w==text));
            }
        }
        // The option of an export wins, and a small picture is worth a word.
        let (dest,out)=export(details,Some("assets/blue.png"))?;
        assert_eq!(colour(&dest)?,[0,0,255,255]);
        assert!(out["warnings"][0].as_str().unwrap().contains("64 pixels wide"));
        let (dest,out)=export(Value::Null,None)?;
        assert_eq!((out.get("version"),out["icon"].as_str(),dest.join("content").join(NATIVE_ICON).exists()),(None,Some("default"),false));
        for (icon,why) in [("photo","must be a PNG"),("tiny","It is 300 by 8"),("clear","transparent"),("gone","cannot read the icon assets/gone.png from game.release.icon")]{
            let path=format!("assets/{icon}.png");
            let said=format!("{:#}",export(json!({"icon":path}),None).unwrap_err());
            assert!(said.contains(why)&&said.contains(&path)&&said.contains("game.release.icon"),"{said}");
            let said=format!("{:#}",export(Value::Null,Some(&path)).unwrap_err());
            assert!(said.contains(&path)&&!said.contains("game.release"),"{said}");
        }
        assert!(format!("{:#}",export(json!({"version":"one"}),None).unwrap_err()).contains("game.release: version is one to four numbers"));
        Ok(())
    }
    #[test]
    fn a_mac_bundle_shows_numbers_and_the_copyright(){
        let text=plist("Quarry","quarry","quarry","1.2.0-beta.1",Some("© A & B"));
        assert!(text.contains("<key>CFBundleShortVersionString</key><string>1.2.0</string>"));
        assert!(text.contains("<true/>\n  <key>NSHumanReadableCopyright</key><string>© A &amp; B</string>\n</dict>"));
        assert!(plist("Quarry","quarry","quarry","0.2.2",None).contains("<true/>\n</dict>"));
    }
    #[test]
    fn compressed_only_and_max_file_bytes_roundtrip_and_verify()->Result<()>{
        let dir = std::env::temp_dir().join(format!(
            "engine-compressed-only-{}-{}",
            std::process::id(),
            crate::store::now()
        ));
        let full = dir.join("full");
        let capped = dir.join("capped");
        let all_compressed = dir.join("all");
        fs::create_dir_all(&full)?;
        let _guard = Staging(dir);

        let build = "0123456789abcdef0123";
        let folder = format!("app-{build}");
        let big_mesh: Vec<u8> = (0..120_000)
            .map(|i| ((i * 7 + (i / 19) * 3) % 41) as u8)
            .collect();
        let small_mesh: Vec<u8> = (0..40_000)
            .map(|i| ((i * 5 + (i / 13)) % 29) as u8)
            .collect();
        let wasm_bytes: Vec<u8> = (0..48_000)
            .map(|i| ((i * 11 + (i / 23)) % 37) as u8)
            .collect();
        let entries_raw: Vec<(&str, &[u8], bool)> = vec![
            ("main.mjs", b"export {}", true),
            ("runtime.mjs", b"export {}", true),
            ("transfer.mjs", b"export function unpack(){}", true),
            ("player.js", b"export {}", true),
            ("player_bg.wasm", &wasm_bytes, true),
            ("world.json", br#"{"game":{},"scene":{"entities":[]}}"#, true),
            ("orders.psbc", b"psbc", true),
            ("scenery.json", br#"{"pages":[{"parts":[{"name":"foundation-aa","bytes":100000,"models":["tower"],"at":[]}]}],"materials":[],"actors":[]}"#, true),
            ("scenery/foundation.mesh", &small_mesh, true),
            ("scenery/foundation-aa.mesh", &big_mesh[..100_000], true),
            ("scenery/bunker.mesh", &big_mesh, false),
            (NOTICES, b"Third-party notices\n", false),
        ];

        let mut catalog = BTreeMap::new();
        for (key, data, startup) in &entries_raw {
            let rel = format!("{folder}/{key}");
            catalog.insert(*key, emit(&full, &rel, data, *startup)?);
        }
        let html = format!(
            r#"<!doctype html><link rel="license" href="{folder}/{NOTICES}"><title>Test</title>"#
        );
        let initial = html.as_bytes();
        let entry_gz = gz(initial)?;
        let entry = json!({
            "path": "index.html",
            "bytes": initial.len(),
            "transfer": entry_gz.len(),
            "gzipSha256": sha(&entry_gz),
            "sha256": sha(initial),
            "type": mime("index.html")
        });
        let manifest = json!({
            "kind": "local-webgpu",
            "schema": 1,
            "wire": WIRE_FORMAT,
            "build": build,
            "project": "bunker",
            "version": crate::VERSION,
            "renderer": "spatial",
            "entry": entry,
            "files": catalog
        });
        let manifest_bytes = serde_json::to_vec(&manifest)?;
        emit(&full, &format!("{folder}/manifest.json"), &manifest_bytes, true)?;
        emit(&full, "manifest.json", &manifest_bytes, true)?;
        emit(&full, "index.html", initial, true)?;
        verify(&full)?;

        // The same for the desktop: only the three documents that a browser asks for first have copies.
        let desktop = full.with_file_name("desktop");
        fs::create_dir_all(&desktop)?;
        let mut native = manifest.clone();
        native["target"] = json!("native");
        for (key, data, startup) in &entries_raw {
            let options = ExportOptions { originals: true, ..Default::default() };
            native["files"][*key] = emit_with_options(&desktop, &format!("{folder}/{key}"), data, *startup, options)?;
        }
        let seal = |manifest: &Value| -> Result<Value> {
            let bytes = serde_json::to_vec(manifest)?;
            emit(&desktop, &format!("{folder}/manifest.json"), &bytes, true)?;
            emit(&desktop, "manifest.json", &bytes, true)?;
            emit(&desktop, "index.html", initial, true)?;
            verify(&desktop)
        };
        seal(&native)?;
        assert!(!desktop.join(format!("{folder}/player_bg.wasm.gz")).exists() && !desktop.join(format!("{folder}/player_bg.wasm.br")).exists());
        let (_, served) = crate::collection::inspect(&desktop)?;
        assert!(served[&format!("{folder}/player_bg.wasm")] == crate::collection::Encoding::Plain && served["index.html"] == crate::collection::Encoding::Gzip);
        let player = Player { target: crate::desktop::Target::host(), bytes: fs::read(std::env::current_exe()?)?, notices: b"notices".to_vec(), extras: vec![], warnings: vec![] };
        native["files"]["interface.pui"] = emit_with_options(&desktop, &format!("{folder}/interface.pui"), b"pui", true, ExportOptions { originals: true, ..Default::default() })?;
        seal(&native)?;
        let app = full.with_file_name("app");
        fs::create_dir_all(&app)?;
        export_native(&desktop, &app, &player, &NativeOptions::default())?;
        assert_eq!(fs::read(app.join("content/scenery/bunker.mesh"))?, big_mesh);
        let mut without = native.clone();
        without["files"].as_object_mut().unwrap().remove("scenery/foundation-aa.mesh");
        let error = seal(&without).unwrap_err().to_string();
        assert!(error.contains("scenery/foundation-aa.mesh") && error.contains("tower"), "{error}");
        // A build for browsers can't leave them out, and a changed file is found.
        native["target"] = json!("any");
        assert!(seal(&native).unwrap_err().to_string().contains("gzip digest"));
        native["target"] = json!("native");
        seal(&native)?;
        fs::write(desktop.join(format!("{folder}/scenery/bunker.mesh")), &small_mesh)?;
        assert!(verify(&desktop).is_err());
        let broken = full.with_file_name("broken");
        fs::create_dir_all(&broken)?;
        assert!(export_native(&desktop, &broken, &player, &NativeOptions::default()).unwrap_err().to_string().contains("differs from the build"));

        // 1. Threshold mode: only the deferred 120 KiB bunker mesh and the 100 KiB of the tower exceed 60 KiB.
        fs::create_dir_all(&capped)?;
        let (capped_proof, converted) = copy_export_with_options(
            &full,
            &capped,
            ExportOptions { compressed_only: false, max_file_bytes: Some(60_000), ..Default::default() },
        )?;
        assert_eq!(converted, 2);
        assert!(capped.join(format!("{folder}/scenery/foundation-aa.mesh.br")).is_file());
        assert_eq!(capped_proof["build"], build);
        let capped_manifest: Value = crate::project::json_file(capped.join("manifest.json"))?;
        let bunker = &capped_manifest["files"]["scenery/bunker.mesh"];
        assert_eq!(bunker["brotli"]["only"], 1);
        assert_eq!(bunker["brotli"]["direct"], 1);
        assert!(bunker.get("gzipSha256").is_none());
        assert_eq!(bunker["bytes"], big_mesh.len() as u64);
        assert_eq!(bunker["sha256"], sha(&big_mesh));
        assert!(!capped.join(format!("{folder}/scenery/bunker.mesh")).exists());
        assert!(!capped.join(format!("{folder}/scenery/bunker.mesh.gz")).exists());
        assert!(capped.join(format!("{folder}/scenery/bunker.mesh.br")).is_file());
        // Files under the threshold keep their uncompressed representation.
        assert!(capped.join(format!("{folder}/scenery/foundation.mesh")).is_file());
        assert!(capped_manifest["files"]["scenery/foundation.mesh"]["brotli"].get("only").is_none());
        // Collection mount serves only the raw .br route for compressed-only entries.
        let (_, served) = crate::collection::inspect(&capped)?;
        assert_eq!(
            served.get(&format!("{folder}/scenery/bunker.mesh.br")),
            Some(&crate::collection::Encoding::Plain)
        );
        assert!(!served.contains_key(&format!("{folder}/scenery/bunker.mesh")));

        // 2. Full compressed-only mode converts all standalone-decodable >=32 KiB assets.
        fs::create_dir_all(&all_compressed)?;
        let (_, all_converted) = copy_export_with_options(
            &full,
            &all_compressed,
            ExportOptions { compressed_only: true, max_file_bytes: None, ..Default::default() },
        )?;
        assert_eq!(all_converted, 4);
        for key in ["player_bg.wasm", "scenery/foundation.mesh", "scenery/foundation-aa.mesh", "scenery/bunker.mesh"] {
            assert!(!all_compressed.join(format!("{folder}/{key}")).exists());
            assert!(all_compressed.join(format!("{folder}/{key}.br")).is_file());
        }

        // Hosted subsets can drop gzip files, never required originals or .br payloads.
        let hosted = || verify_hosted(&all_compressed, ExportOptions::default());
        let copies = release_files(&all_compressed)?;
        let mut omitted = 0;
        for item in &copies {
            if item["brotli"]["only"] != 1 {
                fs::remove_file(all_compressed.join(format!("{}.gz",item["path"].as_str().unwrap())))?;
                omitted += 1;
            }
        }
        assert!(verify(&all_compressed).is_err());
        assert_eq!(verify_originals(&all_compressed)?["manifestSha256"], sha(&fs::read(all_compressed.join("manifest.json"))?));
        let report = hosted()?;
        assert_eq!(report["hosted"]["omittedGzip"], omitted);
        assert_eq!(report["hosted"]["compressedOnlyFiles"], 4);
        assert_eq!(report["hosted"]["verifiedFiles"], copies.len());
        assert!(verify_hosted(&all_compressed,ExportOptions{compressed_only:false,max_file_bytes:Some(1024),..Default::default()}).is_err());
        let sidecar=all_compressed.join("index.html.gz");
        fs::write(&sidecar,b"invalid gzip")?;
        assert!(hosted().is_err());
        fs::remove_file(sidecar)?;
        for file in ["main.mjs","player_bg.wasm.br"] {
            let path=all_compressed.join(&folder).join(file);
            let bytes=fs::read(&path)?;
            fs::remove_file(&path)?;
            assert!(format!("{:#}",hosted().unwrap_err()).contains(file));
            fs::write(&path,b"corrupt")?;
            assert!(hosted().is_err());
            assert!(verify_originals(&all_compressed).is_err());
            fs::write(&path,bytes)?;
        }
        hosted()?;

        // Beside a build that was checked, only what differs is read.
        let checked:Value=crate::project::json_file(full.join("manifest.json"))?;
        let path=full.join(&folder).join("main.mjs");
        let bytes=fs::read(&path)?;
        let beside=|known:&Value|verify_beside(&full,known);
        assert_eq!(beside(&checked)?,verify(&full)?);
        fs::write(&path,vec![b' ';bytes.len()])?;
        assert!(verify(&full).is_err());
        beside(&checked)?;
        for (key,other) in [("sha256",json!("0".repeat(64))),("bytes",json!(1))]{
            let mut older=checked.clone();
            older["files"]["main.mjs"][key]=other;
            assert!(format!("{:#}",beside(&older).unwrap_err()).contains("digest mismatch"));
        }
        assert!(beside(&json!({})).is_err());
        fs::write(&path,&bytes[1..])?;
        assert!(beside(&checked).is_err());
        fs::remove_file(&path)?;
        assert!(beside(&checked).is_err());
        fs::write(&path,bytes)?;
        verify(&full)?;

        // Debug draw is an explicit opt-in recorded only in the two manifest copies.
        assert!(!debug_draw_requested(&json!({}))?);
        assert!(!debug_draw_requested(&json!({"debugDraw":false}))?);
        assert!(debug_draw_requested(&json!({"debugDraw":true}))?);
        assert!(debug_draw_requested(&json!({"debugDraw":"true"})).is_err());
        crate::registry::get("export.web")?.validate(&json!({"session":"s","path":"dist/a","requestKey":"key","debugDraw":true}))?;
        assert!(capped_manifest.get("debugDraw").is_none());
        let marked = capped.parent().unwrap().join("marked");
        fs::create_dir_all(&marked)?;
        let limit = ExportOptions { compressed_only: false, max_file_bytes: Some(60_000), ..Default::default() };
        let (plain_proof, _) = copy_export_with_options(&full, &marked, limit)?;
        let marked_proof = mark_debug_draw(&marked, limit.max_file_bytes)?;
        let marked_manifest: Value = crate::project::json_file(marked.join("manifest.json"))?;
        assert_eq!(marked_manifest["debugDraw"], true);
        assert_eq!(fs::read(marked.join("manifest.json"))?, fs::read(marked.join(format!("{folder}/manifest.json")))?);
        assert_eq!(marked_manifest["build"], build);
        assert_eq!(marked_manifest["files"], capped_manifest["files"]);
        assert_eq!(marked_proof["build"], plain_proof["build"]);
        assert_ne!(marked_proof["manifestSha256"], plain_proof["manifestSha256"]);
        verify_hosted(&marked, limit)?;

        // 3. Verification rejects stray uncompressed files or tampered .br payloads.
        fs::write(capped.join(format!("{folder}/scenery/bunker.mesh")), &big_mesh)?;
        assert!(verify(&capped).is_err());
        fs::remove_file(capped.join(format!("{folder}/scenery/bunker.mesh")))?;
        verify(&capped)?;
        let br_path = capped.join(format!("{folder}/scenery/bunker.mesh.br"));
        let mut tampered = fs::read(&br_path)?;
        tampered[0] ^= 1;
        fs::write(&br_path, &tampered)?;
        assert!(verify(&capped).is_err());

        // 4. Oversized non-standalone asset still fails max_file_bytes cleanly.
        let too_small = full.parent().unwrap().join("too-small");
        fs::create_dir_all(&too_small)?;
        assert!(copy_export_with_options(
            &full,
            &too_small,
            ExportOptions { compressed_only: false, max_file_bytes: Some(1024), ..Default::default() },
        ).is_err());
        Ok(())
    }
}
