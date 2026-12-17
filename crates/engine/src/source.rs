//! Only tracked, reviewed project records are touched by a checkout.
//! A checkout keeps byte hashes (including whitespace) and an explicit recovery intent.
use crate::{error::{fault,id}, project::{local,atomic}};
use anyhow::{Result,ensure,Context};
use serde_json::{Value,json};
use std::{path::Path,collections::{BTreeMap,BTreeSet},fs};
use world::{Project,digest};

pub type Snapshot=BTreeMap<String,String>;
pub type Records=BTreeMap<String,Vec<u8>>;
pub fn lock(p:&Project)->Value{
    let mut kits=BTreeMap::new();
    for(k,v)in &p.kits{
        kits.insert(k,json!({"version":v["version"],"digest":world::fingerprint(v)}));
    }
    json!({"schema":world::ENGINE_API,"engine":env!("CARGO_PKG_VERSION"),"psychoscript":"0.10.0","kits":kits,
        "scripts":world::fingerprint(&p.scripts),"assets":p.assets.iter().map(|(k,v)|(k,&v.digest)).collect::<BTreeMap<_,_>>()})
}
fn pretty(v:&impl serde::Serialize)->Result<Vec<u8>>{
    let mut b=serde_json::to_vec_pretty(v)?;b.push(b'\n');Ok(b)
}
pub fn records(p:&Project)->Result<Records>{
    ensure!(p.game.scene==p.scene.scene,"scene mismatch");
    let mut entries=BTreeMap::new();
    entries.insert("game.json".into(),pretty(&p.game)?);
    entries.insert("game.lock".into(),pretty(&lock(p))?);
    entries.insert(format!("scenes/{}.scene.json",id(&p.scene.scene)?),pretty(&p.scene)?);
    if !p.ui.is_null(){
        let mut config=p.ui.clone();
        for (key,path) in [("jsx","ui/game.jsx"),("css","ui/game.css")]{
            let content=config.as_object_mut().context("invalid UI config")?.remove(key).context("missing UI source")?;
            entries.insert(path.into(),content.as_str().context("UI source must be text")?.as_bytes().to_vec());
        }
        entries.insert("ui/config.json".into(),pretty(&config)?);
    }
    for(k,v)in &p.scripts{entries.insert(format!("scripts/{}.psy",id(k)?),v.as_bytes().to_vec());}
    for(k,v)in &p.kits{entries.insert(format!("kits/{}.json",id(k)?),pretty(v)?);}
    for(k,v)in &p.documents{entries.insert(format!("documents/{}.json",id(k)?),pretty(v)?);}
    for(k,v)in &p.routes{entries.insert(format!("routes/{}.json",id(k)?),pretty(v)?);}
    for(k,v)in &p.assets{entries.insert(format!("assets/{}.asset.json",id(k)?),pretty(v)?);}
    Ok(entries)
}
pub fn ui(base:&Path)->Result<Value>{
    let config=local(base,"ui/config.json")?;
    if !config.exists(){
        ensure!(!local(base,"ui/game.jsx")?.exists()&&!local(base,"ui/game.css")?.exists(),"UI needs a config file");
        return Ok(Value::Null)
    }
    let mut data:Value=crate::project::json_file(config)?;
    ensure!(data.is_object(),"UI config must be a record");
    data["jsx"]=json!(fs::read_to_string(local(base,"ui/game.jsx")?)?);
    data["css"]=json!(fs::read_to_string(local(base,"ui/game.css")?)?);
    Ok(data)
}
pub fn inspect(dir:&Path)->Result<Snapshot>{
    let mut names=["game.json","game.lock","ui/game.jsx","ui/game.css","ui/config.json"].map(str::to_string).to_vec();
    for (sub,ext) in [("scenes",".scene.json"),("kits",".json"),("scripts",".psy"),("routes",".json"),("documents",".json"),("assets",".asset.json")]{
        let path=local(dir,sub)?;
        if path.is_dir(){
            for e in fs::read_dir(&path)?{
                let file=e?.file_name();let Some(f)=file.to_str() else{continue};
                if let Some(k)=f.strip_suffix(ext){
                    id(k)?;names.push(format!("{sub}/{f}"));
                }
            }
        }
    }
    let mut out=Snapshot::new();let mut total=0;
    for name in names{
        let file=local(dir,&name)?;
        if file.exists(){
            let meta=fs::symlink_metadata(&file)?;
            total+=meta.len();ensure!(meta.file_type().is_file()&&total<=32*1024*1024,"invalid or oversized project records");
            out.insert(name,digest(&fs::read(file)?));
        }
    }
    Ok(out)
}
pub fn changes(before:&Snapshot,after:&Snapshot)->Vec<String>{
    before.keys().chain(after.keys()).collect::<BTreeSet<_>>().into_iter().filter(|k|before.get(*k)!=after.get(*k)).cloned().collect()
}
pub fn clean(old:&Snapshot,disk:&Snapshot)->Result<()>{
    if old!=disk{return fault("disk_conflict","Import or reconcile the external edits first",json!({"paths":changes(old,disk),"disk":world::fingerprint(disk),"retry":"workspace.import"}))}
    Ok(())
}
/// Preserve source formatting of unchanged records and any unrelated inactive scene files.
pub fn next(base:&Project,p:&Project,last:&Snapshot)->Result<Snapshot>{
    let old=records(base)?;let new=records(p)?;let mut wanted=last.clone();
    for k in old.keys(){if !new.contains_key(k){wanted.remove(k);}}
    for(k,bytes)in &new{
        if !old.contains_key(k)&&last.contains_key(k){return fault("disk_conflict","Untracked file would be replaced",json!({"path":k}))}
        if k=="game.lock"||old.get(k)!=Some(bytes)||!wanted.contains_key(k){wanted.insert(k.clone(),digest(bytes));}
    }
    Ok(wanted)
}
pub fn apply(dir:&Path,old:&Snapshot,new:&Snapshot,p:&Project)->Result<()>{
    let current=inspect(dir)?;
    if current==*new{return Ok(())}
    for k in changes(old,&current){
        if current.get(&k)!=new.get(&k){return fault("disk_conflict","External edit during checkout",json!({"path":k,"recovery":"preserve and reconcile file"}))}
    }
    let records=records(p)?;
    // Check each touched file again immediately before its atomic replacement.
    for k in changes(&current,new){
        let path=local(dir,&k)?;
        let before=if path.exists(){Some(digest(&fs::read(&path)?))}else{None};
        if before.as_ref()!=current.get(&k){return fault("disk_conflict","File changed during checkout",json!({"path":k}))}
        if let Some(sha)=new.get(&k){
            let data=records.get(&k).context("checkout record missing")?;
            ensure!(&digest(data)==sha,"checkout bytes have changed");
            atomic(path,data)?;
        }else{
            ensure!(old.contains_key(&k),"refuse removal of unrelated file");
            fs::remove_file(path)?;
        }
    }
    clean(new,&inspect(dir)?)
}
