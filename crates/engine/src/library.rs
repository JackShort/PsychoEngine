//! A private, immutable library per actor and service scope. Content identity
//! is separate from the grant, project and original marketplace receipt.
use crate::{assets,error::{Args,id,page,fault},provenance as fab,pack,project,service::Service,store::{self,Db,Session}};
use std::{fs,path::{Path,PathBuf}};
use anyhow::{Result,ensure,Context};
use serde::{Deserialize,Serialize};
use serde_json::{json,Value};
use world::{Asset,fingerprint,digest};
const LIMIT:u64=16*1024*1024*1024;
#[derive(Serialize,Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
struct Record{
    version:u32,owner:String,scope:String,project:String,location:String,revision:String,name:String,
    tags:Vec<String>,asset:Asset,sources:Vec<Value>,
}
struct Cache{root:PathBuf,project:String}
fn hash(s:&str)->Result<&str>{
    ensure!(s.len()==64&&s.bytes().all(|c|c.is_ascii_hexdigit()),"expected full BLAKE3 digest");Ok(s)
}
fn checked(path:&Path,k:&str)->Result<Vec<u8>>{
    let m=fs::symlink_metadata(path)?;
    ensure!(m.is_file()&&m.len()<=LIMIT,"invalid library payload");
    let b=fs::read(path)?;
    ensure!(digest(&b)==k,"content digest mismatch, no change was applied");
    Ok(b)
}
fn persist(path:&Path,k:&str,b:&[u8])->Result<()>{
    if !path.exists(){project::atomic(path,b)?;}
    checked(path,k)?;Ok(())
}
impl Cache{
    fn new(service:&Service,db:&Db)->Result<Self>{
        store::private_dir(&service.state)?;
        let namespace=service.cache_namespace()?;
        let root=project::local(&service.state,&format!("library/{namespace}"))?;
        store::private_dir(&root)?;
        for key in ["items","content"]{store::private_dir(&project::local(&root,key)?)?;}
        Ok(Self{root,project:fingerprint(&db.root)})
    }
    fn item(&self,k:&str)->Result<PathBuf>{project::local(&self.root,&format!("items/{}.json",hash(k)?))}
    fn content(&self,k:&str)->Result<PathBuf>{project::local(&self.root,&format!("content/{}",hash(k)?))}
    fn read(&self,k:&str,s:&Session)->Result<Record>{
        let r:Record=project::json_file(self.item(k)?)?;
        ensure!(r.version==1&&r.owner==s.actor&&fingerprint(&r)==k,"library metadata integrity failure");
        Ok(r)
    }
    fn eligible(&self,db:&Db,s:&Session,r:&Record)->Result<()>{
        if self.project!=r.location&&r.scope!="actor"{
            return fault("library_scope","This item is restricted to its original project",json!({"project":r.project}))
        }
        if !fab::origins(&r.asset).is_empty(){
            s.require("acquire")?;
            fab::authorized(&db.root,&s.actor)?;
        }
        Ok(())
    }
    fn summary(&self,r:&Record,db:&Db,s:&Session)->Value{
        let permitted=self.eligible(db,s,r);
        let origins=fab::origins(&r.asset).into_iter().map(|(v,license)|json!({"provider":v["provider"],"title":v["title"],"seller":v["seller"],
            "uid":v["uid"],"digest":v["digest"],"license":license,"url":v["url"],"file":v["file"],"retained":r.sources.iter().any(|x|x["digest"]==v["digest"])})).collect::<Vec<_>>();
        json!({"item":fingerprint(r),"id":r.name,"format":r.asset.format,"scope":r.scope,"project":r.project,"revision":r.revision,
            "tags":r.tags,"digest":r.asset.digest,"bytes":r.asset.bytes,"settings":fingerprint(&r.asset.settings),
            "sources":origins,"license":r.asset.license,"author":r.asset.author,"eligible":permitted.is_ok(),
            "unavailable":permitted.err().map(|e|crate::error::message("library.use",&e)),
            "permittedUse":{"integration":true,"gameDistribution":r.asset.distribute,"rawDelivery":false}})
    }
    fn add(&self,db:&Db,s:&Session,op:&str,a:&Value)->Result<Value>{
        if let Some(v)=store::receipt(&db.sql,&s.actor,op,store::request(a)?,a)?{return Ok(v)}
        let rev=a.opt("revision").unwrap_or(&s.head);
        let p=store::read(&db.sql,rev)?;
        let name=a.text("id")?;
        let asset=p.assets.get(name).context("unknown asset")?.clone();
        let scope=a.opt("scope").unwrap_or("project");
        ensure!(matches!(scope,"project"|"actor"),"choose project or actor");
        let tags:Vec<String>=serde_json::from_value(a.get("tags").cloned().unwrap_or_else(||json!([])))?;
        ensure!(tags.len()<=32&&tags.iter().all(|v|!v.is_empty()&&v.len()<=128),"at most 32 tags of 1–128 bytes");
        let mut sources=vec![];
        let origins=fab::origins(&asset);
        if !origins.is_empty(){fab::authorized(&db.root,&s.actor)?;}
        for (origin,_) in origins{
            let key=origin.text("digest")?;
            let meta=fab::metadata(&db.root,key)?;
            ensure!(meta==*origin&&meta["free"]==true,"a Fab receipt is missing or differs from the imported source");
            if a.flag("includeSources"){
                let bytes=checked(&fab::source(&db.root,key)?,key)?;
                ensure!(meta["sha256"]==pack::sha(&bytes)&&meta["bytes"]==bytes.len() as u64,"Fab source integrity mismatch");
                persist(&self.content(key)?,key,&bytes)?;
                sources.push(meta);
            }
        }
        let bytes=assets::bytes(&db.root,&asset)?;
        persist(&self.content(&asset.digest)?,&asset.digest,&bytes)?;
        for (d,format) in assets::attached(&asset){
            if let Ok(b)=assets::kept(&db.root,d,format){persist(&self.content(d)?,d,&b)?}
        }
        let r=Record{version:1,owner:s.actor.clone(),project:p.game.id,location:self.project.clone(),
            revision:rev.into(),name:name.into(),asset,tags,scope:scope.into(),sources};
        let k=fingerprint(&r);
        let path=self.item(&k)?;
        if !path.exists(){project::save_json(&path,&r)?;}
        let v=self.summary(&self.read(&k,s)?,db,s);
        store::once(&db.sql,&s.actor,op,a,|sql|{
            store::check_active(sql,s)?;store::event(sql,op,&s.actor,&json!({"item":k,"revision":rev,"asset":name,"scope":scope}))?;Ok(v)
        })
    }
    fn search(&self,db:&Db,s:&Session,a:&Value)->Result<Value>{
        let mut rows=vec![];
        for entry in fs::read_dir(project::local(&self.root,"items")?)?{
            let entry=entry?;
            if !entry.file_type()?.is_file(){continue}
            let name=entry.file_name().to_string_lossy().to_string();
            let Some(k)=name.strip_suffix(".json")else{continue};
            let r=self.read(k,s)?;
            if a.opt("format").is_some_and(|v|v!=r.asset.format)||
                a.opt("digest").is_some_and(|v|v!=r.asset.digest&&!fab::origins(&r.asset).iter().any(|(p,_)|p["digest"]==v)){continue}
            let v=self.summary(&r,db,s);
            if a.flag("eligible")&&v["eligible"]!=true{continue}
            if a.opt("query").is_some_and(|q|!q.to_lowercase().split_whitespace().all(|token|v.to_string().to_lowercase().contains(token))){continue}
            rows.push(v)
        }
        rows.sort_by(|a,b|a.opt("item").cmp(&b.opt("item")));
        let revision=fingerprint(&rows);page(rows,&revision,a)
    }
fn prepare_source(&self,db:&Db,s:&Session,a:&Value,r:&Record)->Result<Value>{
        self.eligible(db,s,r)?;
        let key=hash(a.text("digest")?)?;
        let meta=r.sources.iter().find(|v|v["digest"]==key).context("source was not retained in this item")?;
        let bytes=checked(&self.content(key)?,key)?;
        ensure!(meta["sha256"]==pack::sha(&bytes)&&meta["bytes"]==bytes.len() as u64,"source integrity mismatch");
        let path=fab::source(&db.root,key)?;
        let record=path.with_file_name("source.json");
        if record.exists(){ensure!(fab::metadata(&db.root,key)?==*meta,"source has a different grant")}
        let hit=path.exists();
        persist(&path,key,&bytes)?;
        if !record.exists(){project::save_json(record,meta)?;}
        let result=json!({"item":a["item"],"digest":key,"provider":"Fab","staged":true,"reused":hit,"networkBytes":0,"revisionChanged":false});
        store::once(&db.sql,&s.actor,"library.source",a,|tx|{
            store::check_active(tx,s)?;store::event(tx,"library.source",&s.actor,&result)?;Ok(result)
        })
    }
    fn use_item(&self,db:&Db,s:&Session,a:&Value,r:&Record)->Result<Value>{
        self.eligible(db,s,r)?;
        let name=id(a.text("id")?)?;
        db.edit(s,"library.use",a,|p|{
            ensure!(!p.assets.contains_key(name),"asset ID already exists. Choose another ID and use models.replace if needed");
            let v=&r.asset;
            let bytes=checked(&self.content(&v.digest)?,&v.digest)?;
            ensure!(v.bytes==bytes.len(),"library size mismatch");
            p.assets.insert(name.into(),v.clone());
            assets::validate(p)?;
            if !a.flag("dryRun"){
                assets::persist(&db.root,&v.digest,&bytes)?;
                for (d,_) in assets::attached(v){
                    if let Ok(b)=checked(&self.content(d)?,d){assets::persist(&db.root,d,&b)?}
                }
            }
            Ok(json!({"id":name,"item":a["item"],"asset":v,"networkBytes":0,"prepared":false,"cacheHit":true}))
        })
    }
}
pub fn dispatch(service:&Service,db:&Db,s:&Session,op:&str,a:&Value)->Result<Value>{
    let cache=Cache::new(service,db)?;
    match op{
        "library.add"=>cache.add(db,s,op,a),
        "library.search"=>cache.search(db,s,a),
        _=>{
            let r=cache.read(a.text("item")?,s)?;
            match op{
                "library.inspect"=>Ok(cache.summary(&r,db,s)),
                "library.use"=>cache.use_item(db,s,a,&r),
                "library.source"=>{
                    if let Some(prev)=store::receipt(&db.sql,&s.actor,op,store::request(a)?,a)?{return Ok(prev)}
                    cache.prepare_source(db,s,a,&r)
                }
                _=>anyhow::bail!("unknown library operation")
            }
        }
    }
}
