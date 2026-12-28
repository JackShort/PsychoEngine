//! Immutable source blobs. A reference names exact bytes; acquisition is a local staging step.
use crate::{project,image::Image,error::{Args,id,page}};
use anyhow::{Result,ensure,bail,Context};
use glam::{Vec2,Vec3};
use art::{Mesh,mat,IMPORTED};
use world::{Project,Asset,digest};
use std::{collections::{BTreeMap,BTreeSet},path::Path};
use serde_json::{Value,json};

const MAX_FILE: u64 = world::budgets::DEFAULT_ASSET_MAX_FILE_BYTES;
pub fn users(p:&Project,id:&str)->Vec<String>{
    let mut out=p.scene.entities.iter().filter(|e|e.components.prop.as_ref().and_then(|v|v.asset.as_deref())==Some(id)||e.components.visual.as_ref().is_some_and(|v|v.uses(id))||e.components.gas.as_ref().is_some_and(|g|g.asset==id)).map(|e|e.id.clone()).collect::<Vec<_>>();
    // A spot light shaped by a photometric or projected profile.
    out.extend(p.scene.entities.iter().filter(|e|e.components.light.as_ref().and_then(|l|l.profile.as_ref()).is_some_and(|q|q.asset==id)).map(|e|format!("light:{}",e.id)));
    // The same in a prefab that a streamed world stamps while it runs: the
    // sealed world keeps those prefabs (project::cook_for).
    let stamps=p.game.play.as_ref().and_then(|v|v.levels.as_ref()?.cells.as_ref()?.stream.as_ref()).map(|s|&s.stamps[..]).unwrap_or_default();
    let stamped=stamps.iter().map(|s|s.prefab.as_str()).collect::<BTreeSet<_>>();
    out.extend(stamped.into_iter().filter(|k|p.scene.prefabs.get(*k).and_then(|c|c.light.as_ref()?.profile.as_ref()).is_some_and(|q|q.asset==id)).map(|k|format!("prefab:{k}/light")));
    out.extend(world::levels::stream::stamped_visuals(p).into_iter().filter(|(_,v)|v.uses(id)).map(|(k,_)|format!("prefab:{k}/visual")).collect::<BTreeSet<_>>());
    out.extend(p.game.terrain().users(id));
    out.extend(collision_users(p,id));
    for kind in ["fonts","images"]{
        if p.ui[kind].as_object().is_some_and(|refs|refs.values().any(|v|v.as_str()==Some(id))){out.push(format!("ui:{kind}"))}
    }
    if let Some(v)=p.assets.get(id){if v.format=="prototype"&&v.settings.opt("role").is_some(){out.push(format!("model:{}",v.settings["role"]))}if v.format=="surface"{out.push(format!("material:{}",v.settings["slot"]));}}
    if let Some(c)=world::levels::config(p){
        for (name,level) in &c.scenes{
            if let Some(ground)=&level.terrain{
                out.extend(ground.users(id).into_iter().map(|k|format!("level:{name}:{k}")))
            }
            if level.environment.as_ref().and_then(|e|e.sky.as_ref()).and_then(|s|s.asset.as_deref())==Some(id){
                out.push(format!("level:{name}:sky"));
            }
        }
    }
    if let Some(v)=p.assets.get(id).filter(|v|v.format==crate::baked_light::FORMAT){out.extend(crate::baked_light::users(p,v))}
    if p.game.environment.sky.as_ref().and_then(|s|s.asset.as_deref())==Some(id){out.push("environment.sky".into());}
    if let Some(cue)=p.assets.get(id).and_then(|v|v.settings.opt("cue")){out.push(format!("audio:{cue}"))}
    if p.assets.get(id).is_some_and(|v|v.format=="wav"){
        out.extend(crate::audio::file_users(p,id));
    }
    for (mat_id, mat) in &p.materials {
        if mat.referenced_surfaces().contains(id) {
            out.push(format!("material:{mat_id}"));
        }
    }
    for (inst_id, inst) in &p.material_instances {
        let uses_direct = inst.base_surface.as_deref() == Some(id)
            || p.materials.get(&inst.parent).is_some_and(|parent| {
                inst.params.iter().any(|(name, val)| {
                    parent
                        .params
                        .get(name)
                        .is_some_and(|spec| spec.kind == world::materials::ParamKind::Surface)
                        && matches!(val, world::materials::ParamValue::Text(s) if s == id)
                })
            });
        if uses_direct {
            out.push(format!("materialInstance:{inst_id}"));
        }
    }
    for (asset_id, asset) in &p.assets {
        if !matches!(asset.format.as_str(), "model" | "glb" | "gltf") {
            continue;
        }
        let mut refs = BTreeSet::new();
        if let Some(map) = asset.settings["report"]["materialRefs"].as_object() {
            for val in map.values().filter_map(Value::as_str) {
                refs.insert(val);
            }
        }
        if let Some(map) = asset.settings["materials"].as_object() {
            for entry in map.values() {
                if let Some(val) = entry.opt("material") {
                    refs.insert(val);
                }
            }
        }
        if let Some(val) = asset.settings.opt("material") {
            refs.insert(val);
        }
        if refs.into_iter().any(|mref| mref == id || world::materials::surfaces_used_by(p, mref).contains(id)) {
            out.push(format!("model:{asset_id}"));
        }
    }
    out
}
const MAX_ATTACHED:usize=1024;
pub fn source_name(hash:&str,format:&str)->String{format!("assets/data/{hash}.{format}")}
pub fn validate(p:&Project)->Result<()>{
    let ab=p.budgets().assets;
    ensure!(p.assets.len()<=ab.max_assets,"asset count ({}) exceeds project budget ({}) (raise game.budgets.assets.maxAssets)",p.assets.len(),ab.max_assets);
    let mut budget=0u64;let mut slots=BTreeSet::new();
    for(k,asset)in &p.assets{
        id(k)?;
        ensure!(asset.bytes>0&&(asset.bytes as u64)<=ab.max_file_bytes&&asset.digest.len()==64&&asset.digest.bytes().all(|b|b.is_ascii_hexdigit()),"invalid source metadata for {k}");
        ensure!(matches!(asset.format.as_str(),"glb"|"gltf"|"png"|"ttf"|"otf"|"glyphs"|"svg"|"wav"|"sky"|"surface"|"prototype"|"model"|"profile"|"light"|"volume"),"unsupported format {}",asset.format);
        if asset.format=="volume"{ensure!(asset.bytes<=art::scene::MAX_GAS_CLIP_BYTES,"volume asset {k} exceeds 24 MiB")}
        ensure!(asset.source==source_name(&asset.digest,&asset.format),"asset {k} has a noncanonical source path");
        ensure!(!asset.license.trim().is_empty()&&asset.license.len()<=4096&&!asset.author.trim().is_empty()&&asset.author.len()<=256,"enter an author and license for {k}");
        if asset.format=="wav"{ensure!(world::valid_id(asset.settings.text("cue")?),"audio requires a cue event")}
        else{ensure!(asset.settings.get("cue").is_none(),"only audio assets can play a cue")}
        if let Some(files)=asset.settings.get("files"){
            let known=|f:&Value|f.as_str().and_then(|f|f.split_once('.')).is_some_and(|(d,format)|
                d.len()==64&&d.bytes().all(|b|matches!(b,b'0'..=b'9'|b'a'..=b'f'))&&matches!(format,"png"|"jpg"|"svg"|"glb"|"wav"|"json"|"txt"));
            ensure!(files.as_array().is_some_and(|f|f.len()<=MAX_ATTACHED&&f.iter().all(known)),
                "settings.files of {k} lists up to {MAX_ATTACHED} files as <digest>.<format>");
        }
        if let Some(value)=asset.settings.get("motion"){
            ensure!(matches!(asset.format.as_str(),"model"|"glb"|"gltf"),"motion timing requires a model");
            let timing:world::visual::Motion=serde_json::from_value(value.clone())?;
            world::visual::validate_motion(&timing).map_err(anyhow::Error::msg)?;
        }
        if matches!(asset.format.as_str(),"model"|"glb"|"gltf"){
            art::visual::clips::Precision::read(&asset.settings).map_err(|e|anyhow::anyhow!("model {k}: {e}"))?;
        }
        if asset.format=="surface"{
            let i=asset.settings.int("slot",art::material::MAX_LAYERS as u32)?;ensure!(i<art::material::MAX_LAYERS as u32&&slots.insert(i),"missing, invalid or duplicate material slot {i}");
        }
        budget=budget.saturating_add(asset.bytes as u64);
    }
    for e in &p.scene.entities{
        if let Some(g)=&e.components.gas{
            ensure!(p.assets.get(&g.asset).is_some_and(|a|a.format=="volume"),"{}.Gas needs volume asset {}",e.id,g.asset);
        }
        if let Some(prop)=e.components.prop.as_ref(){
            if let Some(key)=&prop.asset{ensure!(prop.kind=="mesh"&&p.assets.get(key).is_some_and(|v|matches!(v.format.as_str(),"png"|"glb"|"gltf"|"prototype")),"Prop.asset needs a mesh or PNG on a mesh prop")}
        }
    }
    ensure!(budget<=ab.total_bytes,"source assets ({} bytes) exceed configured limit {} bytes. Largest: {}. Lower textureEdge or triangle budgets on these, remove unused assets, or raise game.budgets.assets.totalBytes. Run build.plan with usage:true to list source bytes by asset",budget,ab.total_bytes,
        largest(p).into_iter().take(5).map(|(k,v)|format!("{k} ({:.1} MiB)",v.bytes as f64/1048576.)).collect::<Vec<_>>().join(", "));
    crate::baked_light::validate(p)?;
    crate::importers::validate_preserved(p)
}
fn largest(p:&Project)->Vec<(&String,&Asset)>{
    let mut rows=p.assets.iter().collect::<Vec<_>>();
    rows.sort_by(|a,b|b.1.bytes.cmp(&a.1.bytes).then(a.0.cmp(b.0)));rows
}
/// Source bytes counted the way `validate` counts them, unused assets included.
pub fn source_usage(p:&Project)->Value{
    const ROWS:usize=32;
    let ab=p.budgets().assets;let rows=largest(p);
    let total=|rows:&[(&String,&Asset)]|rows.iter().map(|(_,v)|v.bytes as u64).sum::<u64>();
    let bytes=total(&rows);
    let capped=ab.total_bytes<world::budgets::UNLIMITED_BYTES;
    let mut out=json!({"bytes":bytes,"limit":capped.then_some(ab.total_bytes),"over":bytes.saturating_sub(ab.total_bytes),"assets":rows.len(),
        "largest":rows.iter().take(ROWS).map(|(k,v)|json!({"asset":k,"format":v.format,"bytes":v.bytes,"users":users(p,k).len()})).collect::<Vec<_>>()});
    if rows.len()>ROWS{out["omitted"]=json!({"count":rows.len()-ROWS,"bytes":total(&rows[ROWS..])})}
    out
}
pub fn check_rights(p:&Project)->Result<()>{
    validate(p)?;
    check_collision_rights(p)?;
    for(k,asset)in &p.assets{
        if !users(p,k).is_empty(){ensure!(asset.distribute,"{k} lacks permission to distribute with the exported game")}
    }
    Ok(())
}
/// Name every used asset whose source file is gone, before any work starts.
pub fn check_sources(root:&Path,p:&Project)->Result<()>{
    const NAMED:usize=5;
    let mut gone=Vec::new();
    for(k,asset)in &p.assets{
        if !users(p,k).is_empty()&&!path(root,asset)?.is_file(){gone.push(format!("{k} ({})",asset.source))}
    }
    let more=gone.len().saturating_sub(NAMED);
    ensure!(gone.is_empty(),"the source files of these assets are missing from the project folder: {}{}",gone[..gone.len()-more].join(", "),if more>0{format!(" and {more} more")}else{String::new()});
    Ok(())
}
const GEOMETRY_RECIPE_PREFIX:&str="geometry.output.";
pub(crate) fn collision_users(p:&Project,asset:&str)->Vec<String>{
    p.scene.recipes.iter().filter_map(|(key,r)|{
        let name=key.strip_prefix(GEOMETRY_RECIPE_PREFIX)?;
        if r["kind"]!="collision"{return None}
        r["info"]["source"]["assets"].as_array()?.iter().any(|v|v["id"]==asset).then(||format!("collision:{name}"))
    }).collect()
}
pub(crate) fn check_collision_rights(p:&Project)->Result<()>{
    for (key,r) in &p.scene.recipes{
        if !key.starts_with(GEOMETRY_RECIPE_PREFIX)||r["kind"]!="collision"{continue}
        for v in r["info"]["source"]["assets"].as_array().into_iter().flatten(){
            let id=v.text("id")?;
            if p.assets.get(id).is_none_or(|a|v["digest"]!=a.digest){
                ensure!(v.flag("distribute"),"Collision {key} uses a previous {id} without permission to distribute");
            }
        }
    }
    Ok(())
}
pub fn stale_collision_fits(p:&Project)->Value{
    let mut records=vec![];
    for (key,v) in &p.scene.recipes{
        let Some(id)=key.strip_prefix(GEOMETRY_RECIPE_PREFIX)else{continue};
        if v["kind"]!="collision"{continue}
        let s=&v["info"]["source"];
        let mut issues=vec![];
        if let Some(eid)=s.opt("entity"){
            if let Some(e)=p.by_id(eid){
                if e.components.visual.as_ref().map(world::fingerprint).as_deref()!=s.opt("visual"){
                    issues.push(format!("{eid}: Visual changed"));
                }
                let prior:Option<[f32;16]>=serde_json::from_value(s["matrix"].clone()).ok();
                let m=art::scene::entity_matrix(p,e).to_cols_array();
                if prior.is_none_or(|a|a.iter().zip(m).any(|(x,y)|(x-y).abs()>1e-5)){
                    issues.push(format!("{eid}: placement changed"));
                }
            }else{
                issues.push(format!("{eid}: source removed"));
            }
        }
        for a in s["assets"].as_array().into_iter().flatten(){
            let Some(aid)=a.opt("id")else{continue};
            if p.assets.get(aid).is_none_or(|cur|a["digest"]!=cur.digest||a["distribute"]!=cur.distribute||a["author"]!=cur.author||a["license"]!=cur.license){
                issues.push(format!("{aid}: source asset changed or removed"));
            }
        }
        if !issues.is_empty(){
            records.push(json!({"id":id,"issues":issues,"shapeCount":v["info"]["shapeCount"],"digest":v["info"]["digest"]}));
        }
    }
    Value::Array(records)
}
fn read_bounded(path:&Path,limit:u64)->Result<Vec<u8>>{
    let meta=project::inspect(path)?;
    ensure!(meta.file_type().is_file()&&meta.len()<=limit,"source must be a regular file of at most {} MiB",limit/(1024*1024));project::load(path)
}
fn store(blob:&Path,data:&[u8])->Result<()>{
    if blob.exists(){ensure!(read_bounded(blob,(data.len() as u64).max(MAX_FILE))?==data,"immutable source differs on disk")}
    else{project::atomic(blob,data)?}
    Ok(())
}
/// `store` for the bytes of a file in the project. A large project would
/// otherwise take twice its size, once in `assets/` and once in `.engine/`.
fn share(from:&Path,to:&Path,data:&[u8])->Result<()>{
    if !to.exists()&&project::twin(from,to,data)?{return Ok(())}
    store(to,data)
}
fn blob(root:&Path,hash:&str)->Result<std::path::PathBuf>{project::local(root,&format!(".engine/blobs/{}",id(hash)?))}
pub(crate) fn path(root:&Path,asset:&Asset)->Result<std::path::PathBuf>{
    let private=blob(root,&asset.digest)?;
    if private.is_file(){Ok(private)}else{project::local(root,&asset.source)}
}
pub fn persist(root:&Path,hash:&str,data:&[u8])->Result<()>{store(&blob(root,hash)?,data)}
/// The bytes of an attached file. See [`attached`].
pub fn kept(root:&Path,hash:&str,format:&str)->Result<Vec<u8>>{
    let b=read_bounded(&kept_path(root,hash,format)?,MAX_FILE)?;
    ensure!(digest(&b)==hash,"{hash} does not match its content");Ok(b)
}
fn kept_path(root:&Path,hash:&str,format:&str)->Result<std::path::PathBuf>{
    let private=blob(root,hash)?;
    if private.is_file(){Ok(private)}else{project::local(root,&source_name(hash,format))}
}
pub fn bytes(root:&Path,asset:&Asset)->Result<Vec<u8>>{
    let private=blob(root,&asset.digest)?;
    let path=if private.is_file(){private}else{project::local(root,&asset.source)?};
    ensure!(path.exists(),"source {} is missing from the project folder",asset.source);
    let b=read_bounded(&path,(asset.bytes as u64).max(MAX_FILE))?;
    ensure!(asset.bytes==b.len()&&asset.digest==digest(&b),"source digest mismatch for {}",asset.source);
    if asset.format=="wav"&&let Some(info)=asset.settings.get("pcm"){
        ensure!(crate::audio::budget::pcm_metadata(&b)?==*info,"WAV metadata differs from the immutable source");
    }
    if asset.format=="wav"&&let Some(info)=asset.settings.get("stream"){
        ensure!(crate::audio::stream::parse(&b)?.is_some_and(|v|v.describe()==*info),"streamed audio metadata differs from the immutable source");
    }
    Ok(b)
}
/// More files that belong to an asset, such as the pictures it was made from:
/// their content digests and formats. The importer or plugin that makes the
/// asset lists them in `settings.files` as `<digest>.<format>`. They stay with
/// the project even where that plugin is missing, and never ship in a game.
pub fn attached(asset:&Asset)->impl Iterator<Item=(&str,&str)>{
    asset.settings["files"].as_array().into_iter().flatten().filter_map(|v|v.as_str()?.split_once('.'))
}
/// An attached file that is missing does not harm the asset itself.
pub fn checkout(root:&Path,p:&Project)->Result<()>{
    validate(p)?;
    for(k,v)in &p.assets{
        share(&path(root,v)?,&project::local(root,&v.source)?,&named(root,k,v)?)?;
        for(d,format)in attached(v){if let Ok(b)=kept(root,d,format){share(&kept_path(root,d,format)?,&project::local(root,&source_name(d,format))?,&b)?}}
    }
    Ok(())
}
pub fn archive(root:&Path,p:&Project)->Result<()>{
    validate(p)?;
    for(k,v)in &p.assets{
        share(&path(root,v)?,&blob(root,&v.digest)?,&named(root,k,v)?)?;
        for(d,format)in attached(v){if let Ok(b)=kept(root,d,format){share(&kept_path(root,d,format)?,&blob(root,d)?,&b)?}}
    }
    Ok(())
}
fn named(root:&Path,key:&str,asset:&Asset)->Result<Vec<u8>>{bytes(root,asset).with_context(||format!("asset {key}"))}
fn color(c:Vec3)->u32{
    let c=c.clamp(Vec3::ZERO,Vec3::ONE).map(f32::sqrt)*255.;
    ((c.x.round()as u32)<<16)|((c.y.round()as u32)<<8)|(c.z.round()as u32)
}
fn panel(bytes:&[u8])->Result<Mesh>{
    let img=Image::decode(bytes)?;
    let mut mesh=Mesh::default();
    let width=img.w.min(96);let height=img.h.min(96);
    let aspect=img.w as f32/img.h as f32;
    ensure!((0.02..=50.).contains(&aspect),"invalid panel aspect");
    for y in 0..height{for x in 0..width{
        let uv=Vec2::new((x as f32+0.5)/width as f32,(y as f32+0.5)/height as f32);
        let pixel=img.pixels[(((uv.y*img.h as f32)as u32).min(img.h-1)*img.w+((uv.x*img.w as f32)as u32).min(img.w-1))as usize];
        if pixel[3]<128{continue}
        let material=mat(color(img.linear(uv)),IMPORTED);
        let x0=(x as f32/width as f32-0.5)*aspect;let y0=1.-y as f32/height as f32;
        let a=Vec3::new(x0,y0,0.);let b=a+Vec3::X*(aspect/width as f32);let d=-Vec3::Y/height as f32;
        mesh.quad(a+d,b+d,b,a,material);mesh.quad(a,b,b+d,a+d,material);
    }}
    ensure!(!mesh.verts.is_empty(),"fully transparent panel");Ok(mesh)
}
fn mesh(format:&str,b:&[u8],settings:&Value)->Result<Mesh>{
    match format{
        "glb"|"gltf"=>crate::importers::parse_static_gltf(b,settings),
        "png"=>panel(b),
        _=>bail!("supported file types are GLB, embedded glTF, PNG and PCM WAV")
    }
}
pub fn meshes(base:&Path,p:&Project)->Result<BTreeMap<String,Mesh>>{
    validate(p)?;
    let vertex_limit=p.budgets().geometry.vertices;
    let mut out=BTreeMap::new();let mut vertices=0usize;
    for(k,v)in &p.assets{
        if matches!(v.format.as_str(),"wav"|"sky"|"surface"|"model"|"profile"|"light"|"volume"){continue}
        if v.format!="prototype"&&!p.scene.entities.iter().any(|e|e.components.prop.as_ref().and_then(|p|p.asset.as_deref())==Some(k.as_str())){continue}
        let b=bytes(base,v)?;
        if v.format=="prototype"{
            let [low,high]=crate::importers::decode_prototype(&b,&v.settings)?;
            vertices+=low.verts.len()+high.verts.len();
            ensure!(vertices<=vertex_limit,"imported mesh budget exceeded");
            out.insert(format!("{k}~base"),low);out.insert(k.clone(),high);continue
        }
        let m=mesh(&v.format,&b,&v.settings)?;
        vertices+=m.verts.len();ensure!(vertices<=vertex_limit,"imported mesh budget exceeded");out.insert(k.clone(),m);
    }
    Ok(out)
}
/// The caller can spell the project folder differently from the open session
/// (for example /var and /private/var on macOS). Resolve only the folder above
/// assets, so project::local still sees every link inside the project.
fn import_path(root:&Path,path:&Path)->Result<std::path::PathBuf>{
    let relative=if !path.is_absolute(){
        path
    }else if let Ok(relative)=path.strip_prefix(root){
        relative
    }else{
        let root=project::canonical(root)?;
        let prefix=path.ancestors()
            .filter(|p|p.file_name().is_some_and(|s|s=="assets"))
            .filter_map(Path::parent)
            .find(|p|project::canonical(p).is_ok_and(|folder|folder==root))
            .context("source must be in this project's assets/ folder")?;
        path.strip_prefix(prefix)?
    };
    let source=project::portable(relative)?;
    ensure!(source.starts_with("assets/")&&!source.starts_with("assets/data/"),"place local sources beneath assets/ outside the immutable data folder");
    project::local(root,&source)
}

pub fn import(root:&Path,p:&mut Project,a:&Value)->Result<Value>{
    let key=id(a.text("id")?)?;
    let path=import_path(root,Path::new(a.text("path")?))?;
    let format=path.extension().and_then(|s|s.to_str()).context("missing file extension")?.to_ascii_lowercase();
    let surface=a["settings"].opt("kind")==Some("surface");
    let profile=a["settings"].opt("kind")==Some("profile");
    if profile{
        ensure!(matches!(format.as_str(),"ies"|"png"|"jpg"|"jpeg"),"use an IES file or a PNG or JPEG image for a light profile");
    }
    if surface{
        ensure!(matches!(format.as_str(),"png"|"jpg"|"jpeg"|"webp"|"tga"|"ktx2"|"zip"|"glb"),"use a PNG, JPEG, WebP, TGA, KTX2, GLB or ZIP for a named surface");
        ensure!(!a["settings"].flag("interface"),"import UI images and PBR surfaces separately");
    }
    // A music-length recording is hashed and decoded from disk in pieces.
    let stream=a["settings"].get("stream").is_some_and(|v|!v.is_null());
    if stream{
        ensure!(a["settings"]["stream"]==true&&!surface,"settings.stream must be true, on a recording");
        let (cooked,report,hash)=crate::audio::stream::import(&path,&format,&a["settings"])?;
        if let Some(pin)=a.opt("digest"){ensure!(pin==hash,"source digest mismatch")}
        let info=crate::audio::stream::parse(&cooked)?.context("invalid cooked stream")?.describe();
        let mut settings=json!({"cue":a["settings"].opt("cue").unwrap_or(key),"stream":info,"sourceDigest":hash,
            "recipe":a["settings"],"report":report,"importer":1});
        if let Some(caption)=a["settings"].get("caption"){settings["caption"]=caption.clone()}
        return finish(root,p,a,key,"wav".into(),cooked,settings,report)
    }
    let ab=p.budgets().assets;
    let max_file=ab.max_file_bytes;
    let convert=matches!(format.as_str(),"fbx"|"obj"|"zip"|"usd"|"usda"|"usdc"|"usdz")||matches!(format.as_str(),"glb"|"gltf")&&(a["settings"].flag("visual")||crate::importers::prep_requested(&a["settings"])||project::inspect(&path)?.len()>max_file);
    let raw=if convert||surface{
        let meta=project::inspect(&path)?;
        let raw_cap=max_file.max(384*1024*1024);
        ensure!(meta.is_file()&&meta.len()<=raw_cap,"local model or surface source must be a regular file up to {} MiB",raw_cap/(1024*1024));
        project::load(&path)?
    }else{read_bounded(&path,max_file)?};
    // Compressed or quantized glTF geometry is only readable by the model pipeline.
    let convert=convert||!surface&&matches!(format.as_str(),"glb"|"gltf")&&crate::importers::compressed_gltf(&raw);
    let hash=digest(&raw);
    if let Some(pin)=a.opt("digest"){ensure!(pin==hash,"source digest mismatch")}
    let mut settings=a.get("settings").cloned().unwrap_or_else(||json!({}));
    ensure!(settings.is_object(),"settings must be an object");
    let file=path.file_name().and_then(|s|s.to_str()).context("invalid asset filename")?;
    let (format,raw,report)=if profile{
        let raster=if format=="ies"{
            let text=std::str::from_utf8(&raw).context("an IES file must be text")?;
            world::light_profile::photometric(&world::light_profile::parse_ies(text).map_err(anyhow::Error::msg)?)
        }else{
            let image=::image::load_from_memory(&raw).context("unreadable profile image")?.to_rgba8();
            world::light_profile::projected(image.as_raw(),image.width() as usize,image.height() as usize).map_err(anyhow::Error::msg)?
        };
        let report=json!({"mapping":raster.mapping.name(),"size":world::light_profile::SIZE,"channels":raster.channels,
            "solidAngle":raster.solid_angle,"peakCandela":raster.peak_candela,"lumens":raster.lumens,"source":file});
        settings=json!({"kind":"profile","profile":raster.settings(),"sourceDigest":hash,"report":report,"importer":1});
        ("profile".to_string(),raw,report)
    }else if surface{
        let (packed,report)=crate::surfaces::import_local(p,key,&format,&raw,&settings)?;
        within_limit(&packed,&report,max_file)?;
        settings=json!({"slot":report["slot"],"flags":report["flags"],"sourceDigest":hash,"recipe":settings,"report":report,"importer":1});
        ("surface".to_string(),packed,report)
    }else if convert{
        let (packed,mut report)=crate::importers::import_local_with_limit(file,&raw,&settings,max_file)?;
        within_limit(&packed,&report,max_file)?;
        crate::importers::separate_motion(&mut settings,&mut report);
        settings["sourceDigest"]=json!(hash);settings["report"]=report.clone();settings["importer"]=json!(2);
        ("model".to_string(),packed,report)
    }else if matches!(format.as_str(),"glb"|"gltf"){
        let mut report=crate::importers::describe_model(file,&raw,&settings)?;
        crate::importers::separate_motion(&mut settings,&mut report);
        settings["report"]=report.clone();
        (format,raw,report)
    }else if matches!(format.as_str(),"ttf"|"otf"|"svg")||format=="png"&&settings.flag("interface"){
        let report=crate::ui::describe_asset(&format,&raw)?;
        (format,raw,report)
    }else if format=="wav"{
        let pcm=crate::audio::budget::pcm_with_budget(&raw,ab).context("a longer recording imports with settings.stream:true or higher game.budgets.assets")?;
        let rate=pcm["sampleRate"].as_u64().unwrap();
        let seconds=pcm["frames"].as_u64().unwrap() as f64/rate as f64;
        let report=json!({"rate":rate,"seconds":seconds,"channels":pcm["channels"],"frames":pcm["frames"]});
        settings["pcm"]=pcm;
        (format,raw,report)
    }else{
        let m=mesh(&format,&raw,&settings)?;
        (format,raw,json!({"vertices":m.verts.len(),"triangles":m.indices.len()/3,"sphere":m.bounds(),"meters":true,"material":"baked vertex PBR"}))
    };
    finish(root,p,a,key,format,raw,settings,report)
}
/// A cooked model or surface is stored within `game.budgets.assets.maxFileBytes` (default 24 MiB).
/// Virtual material pages count toward it, so say what they take.
pub(crate) fn within_limit(packed:&[u8],report:&Value,limit:u64)->Result<()>{
    if (packed.len() as u64)<=limit{return Ok(())}
    let virt=&report["virtualTexture"];
    let pages=virt["bytes"].as_u64().unwrap_or(0)+virt["layers"].as_array().into_iter().flatten().filter_map(|l|l["bytes"].as_u64()).sum::<u64>();
    let mib=|n:f64|n/(1024.*1024.);
    let lim_mib=mib(limit as f64);
    if pages>0{
        anyhow::bail!("the cooked asset is {:.1} MiB, over the {:.0} MiB asset limit. Its virtual material pages take {:.1} MiB. Lower textureEdge to 2048 or raise game.budgets.assets.maxFileBytes",mib(packed.len() as f64),lim_mib,mib(pages as f64))
    }
    anyhow::bail!("the cooked asset is {:.1} MiB, over the {:.0} MiB asset limit (raise game.budgets.assets.maxFileBytes)",mib(packed.len() as f64),lim_mib)
}
#[allow(clippy::too_many_arguments)]
fn finish(root:&Path,p:&mut Project,a:&Value,key:&str,format:String,raw:Vec<u8>,settings:Value,report:Value)->Result<Value>{
    let hash=digest(&raw);
    let asset=Asset{source:source_name(&hash,&format),digest:hash.clone(),format,license:a.text("license")?.into(),
        author:a.text("author")?.into(),distribute:a.flag("distribute"),bytes:raw.len(),settings};
    let old=p.assets.insert(key.into(),asset.clone());
    // The pin stays out of the reply: it carries the whole rig and its keys.
    let mut out=json!({"id":key,"asset":asset,"sha256":crate::pack::sha(&raw),"report":report,"importer":report["importer"].as_u64().unwrap_or(1)});
    if let Some(pin)=crate::pose_binding::replaced(p,key,old.as_ref(),&raw,a.flag("rebind"))?{out["binding"]=pin}
    validate(p)?;
    if !a.flag("dryRun"){store(&blob(root,&hash)?,&raw)?}
    Ok(out)
}
pub fn inspect(root:&Path,p:&Project,rev:&str,op:&str,a:&Value)->Result<Value>{
    if op=="asset.inspect"{
        let name=a.text("id")?;
        let v=p.assets.get(name).context("unknown asset")?;
        let mut result = json!({"asset":v,"id":name,"users":users(p,name),"revision":rev});
        if a.flag("verify") || a.flag("variants") {
            // Re-read and validate the exact blob exposed to a package cooker.
            let data = bytes(root,v)?;
            result["sha256"]=json!(crate::pack::sha(&data));
            if a.flag("variants") {
                result["variants"] = Value::Array(
                    crate::surfaces::leaf_clusters::fingerprints(name, v, &data)?
                );
            }
        }
        Ok(result)
    }else{
        let rows=p.assets.iter().filter(|(k,v)|a.opt("search").is_none_or(|s|k.contains(s)||v.author.contains(s)||v.format==s))
          .map(|(name,v)|json!({"id":name,"digest":v.digest,"format":v.format,"bytes":v.bytes,"distribute":v.distribute,"license":v.license,"users":users(p,name)})).collect();
        page(rows,rev,a)
    }
}

#[cfg(all(test,unix))]
#[test]
fn asset_import_accepts_project_aliases_but_rejects_linked_sources()->Result<()>{
    use std::{fs,os::unix::fs::symlink};
    let work=std::env::temp_dir().join(format!("pe-import-alias-{}",std::process::id()));
    fs::create_dir(&work)?;
    let project=work.join("project");
    let alias=work.join("alias");
    fs::create_dir_all(project.join("assets/props"))?;
    fs::create_dir_all(project.join("assets/data"))?;
    fs::create_dir_all(work.join("other/assets"))?;
    symlink(&project,&alias)?;
    let root=project::canonical(&project)?;
    let name=Path::new("assets/props/chair.glb");
    fs::write(root.join(name),b"chair")?;
    for source in [name.to_path_buf(),root.join(name),alias.join(name)] {
        assert_eq!(import_path(&root,&source)?,root.join(name));
    }
    symlink(root.join(name),root.join("assets/link.glb"))?;
    symlink(work.join("other"),root.join("assets/elsewhere"))?;
    for source in [
        alias.join("assets/link.glb"),alias.join("assets/elsewhere/model.glb"),
        alias.join("assets/data/blob.glb"),alias.join("assets/../game.json"),
        work.join("other/assets/chair.glb"),
    ] {
        assert!(import_path(&root,&source).is_err(),"accepted {source:?}");
    }
    fs::remove_dir_all(work)?;
    Ok(())
}

#[cfg(test)]
mod profile_tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    /// A profile that only a stamped prefab's light names is used: sealing
    /// keeps it for the lamps the streamed world places.
    #[test]
    fn stamped_prefab_lights_use_their_profiles() {
        let lamp = json!({"Transform":{"translation":[0,4,0]},
            "Light":{"color":"#ffffff","lumens":1000,"radius":8,"spot":{"direction":[0,-1,0],"inner":30,"outer":40},"profile":{"asset":"beam"}}});
        let stamps = json!([{"id":"lamps","prefab":"lamp","count":1,"seed":1}]);
        let cells = json!({"size":32,"origins":{"start":[0,0,0]},"focus":"hero",
            "stream":{"extent":{"min":[-1,0,-1],"max":[1,0,1]},"assign":true,
                "budget":{"maxLive":9,"loadsPerTick":4,"maxEntities":256,"maxParked":8},"stamps":stamps}});
        let asset = json!({"digest":"0".repeat(64),"format":"profile","source":"","license":"CC0","author":"test","distribute":true,"bytes":1});
        let mut p: Project = serde_json::from_value(json!({
            "game":{"schema":1,"id":"lamps","name":"Lamps","scene":"lamps","seed":1,"tickLimit":100,"rules":"main",
                "terrain":{"form":"flat","water":"dry"},"environment":{},
                "play":{"state":{},"levels":{"version":1,"initial":"start","shared":["hero"],"scenes":{"start":{}},"cells":cells}}},
            "scene":{"schema":1,"scene":"lamps","prefabs":{"lamp":lamp},"entities":[
                {"id":"hero","name":"Hero","components":{"Transform":{"translation":[0,1,0]}}}]},
            "assets":{"beam":asset},
            "scripts":{"main":""},
        }))
        .unwrap();
        assert_eq!(users(&p, "beam"), ["prefab:lamp/light"]);
        // A prefab no stamp places is not part of the sealed world.
        p.game.play.as_mut().unwrap().levels.as_mut().unwrap().cells.as_mut().unwrap().stream.as_mut().unwrap().stamps.clear();
        assert!(users(&p, "beam").is_empty());
    }

    /// Where the disk keeps the first block of a file.
    #[cfg(target_os = "macos")]
    fn first_block(path: &Path) -> i64 {
        use std::os::fd::AsRawFd;
        let file = fs::File::open(path).unwrap();
        let mut at = libc::log2phys { l2p_flags: 0, l2p_contigbytes: 4096, l2p_devoffset: 0 };
        assert_eq!(unsafe { libc::fcntl(file.as_raw_fd(), libc::F_LOG2PHYS_EXT, &mut at) }, 0);
        at.l2p_devoffset
    }

    #[test]
    fn a_project_and_its_store_share_the_blocks_of_an_asset() {
        let root = std::env::temp_dir().join(format!("psychoengine-shared-blocks-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let data = (0..200_000u32).flat_map(u32::to_le_bytes).collect::<Vec<_>>();
        let hash = digest(&data);
        let asset = world::Asset {
            source: source_name(&hash, "png"),
            digest: hash.clone(),
            format: "png".into(),
            license: "CC0".into(),
            author: "test".into(),
            distribute: true,
            bytes: data.len(),
            settings: json!({}),
        };
        let source = root.join(&asset.source);
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, &data).unwrap();
        let mut p = world::fixtures::example();
        p.assets.insert("hero".into(), asset);

        archive(&root, &p).unwrap();
        let kept = blob(&root, &hash).unwrap();
        assert_eq!(fs::read(&kept).unwrap(), data);
        #[cfg(target_os = "macos")]
        assert_eq!(first_block(&source), first_block(&kept));

        // And back again.
        fs::remove_file(&source).unwrap();
        checkout(&root, &p).unwrap();
        assert_eq!(fs::read(&source).unwrap(), data);
        #[cfg(target_os = "macos")]
        assert_eq!(first_block(&source), first_block(&kept));

        // They are still two files. Damage to one leaves the other whole.
        fs::write(&source, b"scribble").unwrap();
        assert_eq!(fs::read(&kept).unwrap(), data);
        assert!(checkout(&root, &p).unwrap_err().to_string().contains("immutable source differs"));

        // The copy itself succeeds. Of a write-protected file it may not, and leaves nothing then.
        let other = root.join("other");
        assert!(project::twin(&kept, &other, &data).unwrap());
        assert_eq!(fs::read(&other).unwrap(), data);
        fs::remove_file(&other).unwrap();
        let free = fs::metadata(&kept).unwrap().permissions();
        let mut protected = free.clone();
        protected.set_readonly(true);
        fs::set_permissions(&kept, protected).unwrap();
        assert_eq!(project::twin(&kept, &other, &data).unwrap(), other.exists());
        let _ = fs::remove_file(&other);
        fs::set_permissions(&kept, free).unwrap();

        // A file that holds something else is no source of a copy.
        assert!(!project::twin(&source, &other, &data).unwrap());
        assert!(!other.exists());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 2, "no part is left behind");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_missing_source_is_named_with_its_asset() {
        let root = std::env::temp_dir().join(format!("psychoengine-missing-source-{}", std::process::id()));
        fs::create_dir_all(root.join("assets")).unwrap();
        let mut p = world::fixtures::example();
        let digest = "a".repeat(64);
        p.assets.insert("hero".into(), world::Asset {
            source: source_name(&digest, "png"),
            digest,
            format: "png".into(),
            license: "CC0".into(),
            author: "test".into(),
            distribute: true,
            bytes: 64,
            settings: json!({}),
        });
        let said = format!("{:#}", archive(&root, &p).unwrap_err());
        assert_eq!(said, format!("asset hero: source {} is missing from the project folder", p.assets["hero"].source));
        // An export needs only the assets that are used.
        assert!(check_sources(&root, &p).is_ok());
        p.ui = json!({"images":{"face":"hero"}});
        let said = check_sources(&root, &p).unwrap_err().to_string();
        assert!(said.ends_with(&format!("project folder: hero ({})", p.assets["hero"].source)), "{said}");
        let said = import(&root, &mut p, &json!({"id":"lamp","path":"assets/lamp.png"})).unwrap_err().to_string();
        assert!(said.starts_with("read ") && said.contains("lamp.png: "), "{said}");
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn asset_validation_honors_project_budget_overrides() {
        let mut p = world::fixtures::example();
        let digest = "a".repeat(64);
        p.assets.insert(
            "hero".into(),
            world::Asset {
                digest: digest.clone(),
                format: "model".into(),
                source: source_name(&digest, "model"),
                license: "CC0".into(),
                author: "test".into(),
                distribute: true,
                bytes: 64 * 1024 * 1024, // 64 MiB — exceeds default 24 MiB web cap
                settings: json!({}),
            },
        );
        // Unconstrained default accepts a 64 MiB asset with no extra config.
        assert!(validate(&p).is_ok());

        // Opt-in web profile enforces the 24 MiB single-file browser cap.
        p.game.budgets = Some(serde_json::from_value(json!({ "profile": "web" })).unwrap());
        assert!(validate(&p).is_err());

        // Switching to desktop profile or raising assets.maxFileBytes permits it cleanly.
        p.game.budgets = Some(serde_json::from_value(json!({ "profile": "desktop" })).unwrap());
        assert!(validate(&p).is_ok());

        // Explicit custom per-file ceiling enforces exactly what the developer chose.
        p.assets.get_mut("hero").unwrap().bytes = 400 * 1024 * 1024;
        p.game.budgets = Some(
            serde_json::from_value(json!({
                "assets": { "maxFileBytes": 256 * 1024 * 1024u64 }
            }))
            .unwrap(),
        );
        assert!(validate(&p).is_err());
        p.game.budgets = Some(
            serde_json::from_value(json!({
                "target": "native",
                "assets": { "maxFileBytes": 512 * 1024 * 1024u64 }
            }))
            .unwrap(),
        );
        assert!(validate(&p).is_ok());
    }
}
