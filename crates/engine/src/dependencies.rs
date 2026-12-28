//! Revision-bound dependency edges. A -> B means that A consumes B. Cooked
//! page ownership comes from each sealed build, never from today's slot order.
use crate::{assets,error::{Args,page},jobs,pack,project,source,store::{self,Db,Session}};
use anyhow::{ensure,Context,Result};
use serde_json::{Value,json};
use std::collections::{BTreeMap as Map,BTreeSet as Set,VecDeque};
use world::{Project,digest,fingerprint};

mod relations;

#[derive(Default)]
struct Graph{
    nodes:Map<String,Value>,
    inputs:Map<String,Set<(String,String)>>,
    outputs:Map<String,Set<(String,String)>>,
    warnings:Vec<Value>
}
fn file_role(path:&str)->&'static str{
    match path.split('/').next().unwrap_or(""){
        "game.json"=>"settings","game.lock"=>"lock","assets"=>"asset descriptor","scripts"=>"psychoscript",
        "documents"=>"plugin source","kits"=>"kit","ui"=>"interface","routes"=>"replay","scenes"=>"scene",
        "materials"=>"material","material-instances"=>"material instance","material-functions"=>"material function",
        _=>"source"
    }
}
fn members(v:&Value)->impl Iterator<Item=&Value>{v.as_array().into_iter().flatten()}
fn asset(key:&str)->String{format!("asset:{key}")}
fn entity(key:&str)->String{format!("entity:{key}")}
fn attachment(key:&str)->String{format!("file:assets/{key}.asset.json")}
fn file(path:&str)->String{format!("file:{path}")}
fn sha(hash:&str)->String{format!("source:{hash}")}
fn blob(hash:&str)->String{format!("blob:{hash}")}

impl Graph{
    fn node(&mut self,id:String,kind:&str,hash:&str,mut v:Value){
        v["id"]=json!(id);v["kind"]=json!(kind);v["digest"]=json!(hash);
        if v.get("algorithm").is_none(){v["algorithm"]=json!("blake3")}
        self.nodes.insert(id,v);
    }
    fn edge(&mut self,user:&str,input:&str,reason:&str){
        if user==input{return}
        self.inputs.entry(user.into()).or_default().insert((input.into(),reason.into()));
        self.outputs.entry(input.into()).or_default().insert((user.into(),reason.into()));
    }
    fn project(p:&Project)->Result<Self>{
        let mut g=Self::default();
        for (name,data) in source::records(p)?{
            let role=file_role(&name);
            g.node(file(&name),"file",&digest(&data),json!({"path":name,"bytes":data.len(),"role":role,"representation":"canonical revision"}));
            if matches!(role,"asset descriptor"|"psychoscript"|"kit"){g.edge("file:game.lock",&file(&name),"pins content")}
        }
        let scene=&format!("file:scenes/{}.scene.json",p.scene.scene);
        g.node("scene".into(),"scene",&fingerprint(&p.scene),json!({"name":p.scene.scene}));
        g.edge("scene",scene,"scene document");
        g.edge("scene","file:game.json","simulation and render settings");
        for (id,src) in &p.scripts{
            let script=&format!("script:{id}");
            g.node(script.clone(),"script",&digest(src.as_bytes()),json!({"bytes":src.len()}));
            g.edge(script,&file(&format!("scripts/{id}.psy")),"module source");
            if p.game.rules==*id{g.edge("file:game.json",script,"entry module")}
            if let Some(sdk)=p.game.play.as_ref().and_then(|s|s.sdk.as_ref()){
                for (key,behavior)in &sdk.behaviors{
                    if &behavior.script==id{
                        g.edge("file:game.json",script,&format!("behavior {key}"));
                    }
                }
            }
        }
        for key in p.kits.keys(){
            let u=&file(&format!("kits/{key}.json"));
            g.edge("scene",u,if p.game.requirements.contains(key){"required kit"}else{"installed kit definition"});
            let kit=&p.kits[key];
            for dependency in kit["requires"].as_array().into_iter().flatten().filter_map(Value::as_str){
                if let Some((name,_))=dependency.split_once('@'){g.edge(u,&file(&format!("kits/{name}.json")),dependency)}
            }
            for id in kit["sdk"]["scripts"].as_object().into_iter().flat_map(|m|m.keys()){
                g.edge(&format!("script:{id}"),u,"pinned behavior implementation")
            }
            for id in kit["sdk"]["prefabs"].as_object().into_iter().flat_map(|m|m.keys()){
                g.edge(&format!("prefab:{id}"),u,"pinned prefab definition")
            }
        }
        for (key,doc) in &p.documents{
            let node=file(&format!("documents/{key}.json"));
            if doc["plugin"].is_string() {
                for input in doc["assets"].as_object().into_iter().flat_map(|m|m.keys()){
                    g.edge(&node,&file(&format!("assets/{input}.asset.json")),"compiler input");
                }
            }
        }
        for key in p.routes.keys(){
            g.edge(&file(&format!("routes/{key}.json")),"scene","replay exercises this scene");
        }
        for (id,v) in &p.scene.recipes{
            let key=&format!("geometry:{id}");
            g.node(key.clone(),"geometry",&fingerprint(v),json!({}));
            g.edge(scene,key,"generated content");
            for (k,a) in &p.assets{
                if contains(v,k)||contains(v,&a.digest){g.edge(key,&asset(k),"recipe asset reference")}
            }
            if let Some(items)=v["dependsOn"].as_array(){
                for target in items.iter().filter_map(Value::as_str){
                    if p.scene.recipes.contains_key(target){g.edge(key,&format!("geometry:{target}"),"recipe dependsOn")}
                }
            }
        }
        for (id,components) in &p.scene.prefabs{
            let key=&format!("prefab:{id}");
            g.node(key.clone(),"prefab",&fingerprint(components),json!({}));
            g.components(p,key,components);
            g.edge(scene,key,"prefab definition");
        }
        for e in &p.scene.entities{
            let key=&entity(&e.id);
            g.node(key.clone(),"entity",&fingerprint(&e),json!({"label":e.name}));
            g.components(p,key,&e.components);
            g.edge(scene,key,"serialized entity");
            if let Some(parent)=&e.parent{g.edge(key,&entity(parent),"inherits transform")}
            if let Some(b)=p.scene.instances.get(&e.id){g.edge(key,&format!("prefab:{}",b.prefab),"prefab instance")}
        }
        if !p.ui.is_null(){
            g.node("interface".into(),"interface",&fingerprint(&p.ui),json!({}));
            for key in ["ui/game.jsx","ui/game.css","ui/config.json"]{
                g.edge("interface",&file(key),"compiled portable interface")
            }
        }
        g.domains(p);
        for (id,a) in &p.assets{g.add_asset(p,id,a)}
        Ok(g)
    }
    fn components(&mut self,p:&Project,key:&str,c:&world::Components){
        if let Some(id)=c.prop.as_ref().and_then(|v|v.asset.as_ref()){self.edge(key,&asset(id),"Prop.asset")}
        if let Some(g)=&c.gas{self.edge(key,&asset(&g.asset),"Gas.asset")}
        if let Some(v)=&c.visual{
            for name in p.assets.keys().filter(|n|v.uses(n)){self.edge(key,&asset(name),"Visual model or material")}
            for name in p.materials.keys().filter(|n|v.uses(n)){self.edge(key,&format!("material:{name}"),"Visual material")}
            for name in p.material_instances.keys().filter(|n|v.uses(n)){self.edge(key,&format!("material-instance:{name}"),"Visual material instance")}
        }
        if let Some(driver)=&c.driver{
            for (k,b)in &driver.bindings{
                if let Some(behavior)=p.game.play.as_ref().and_then(|g|g.sdk.as_ref()).and_then(|d|d.behaviors.get(&b.module)){
                    self.edge(key,&format!("behavior:{}",b.module),&format!("Driver.bindings.{k}"));
                    self.edge(key,&format!("script:{}",behavior.script),&format!("Driver.bindings.{k}"));
                }
            }
        }
    }
    fn add_asset(&mut self,p:&Project,id:&str,a:&world::Asset){
        let key=&asset(id);
        let data=&blob(&a.digest);
        let settings=&format!("settings:{id}");
        let record=&attachment(id);
        let users=assets::users(p,id);
        self.node(key.clone(),"asset",&a.digest,json!({"format":a.format,"author":a.author,"license":a.license,"distribute":a.distribute,"bytes":a.bytes,"runtime":!users.is_empty()}));
        self.node(settings.clone(),"settings",&fingerprint(&a.settings),json!({"format":a.format,"importer":a.settings["importer"]}));
        self.node(data.clone(),"blob",&a.digest,json!({"bytes":a.bytes,"format":a.format}));
        self.node(file(&a.source),"file",&a.digest,json!({"path":a.source,"bytes":a.bytes,"role":"immutable asset","representation":"exact bytes"}));
        self.edge(key,record,"source descriptor");self.edge(key,data,"pinned content");
        self.edge(key,settings,"import settings");
        self.edge(record,settings,"stored options");
        self.edge(data,&file(&a.source),"project payload");
        let mut inherited=false;
        for input in members(&a.settings["inputs"]){
            let Some(hash)=input.opt("digest")else{continue};
            inherited=true;
            let origin=if let Some(k)=input.opt("id").filter(|k|p.assets.get(*k).is_some_and(|v|v.digest==hash)){
                asset(k)
            }else{
                let origin=sha(hash);
                self.nodes.entry(origin.clone()).or_insert_with(||json!({"id":origin,"digest":hash,"algorithm":"blake3","kind":"source","name":input["id"],"license":input["license"],"archived":true}));
                origin
            };
            self.edge(key,&origin,"pinned preparation input");
        }
        if let Some(d)=a.settings.opt("sourceDigest"){
            let origin=sha(d);
            self.node(origin.clone(),"source",d,json!({"format":a.settings["sourceFormat"]}));
            self.edge(key,&origin,"imported model source");inherited=true;
        }
        for (meta,license) in crate::provenance::origins(a){
            let Some(hash)=meta.opt("digest")else{continue};
            let origin=sha(hash);
            self.node(origin.clone(),"source",hash,json!({"listing":meta["uid"],"title":meta["title"],"provider":"Fab","file":meta["file"],"format":meta["format"],"bytes":meta["bytes"],"license":license,"sha256":meta["sha256"]}));
            self.edge(key,&origin,"licensed source file");inherited=true;
        }
        if !inherited{
            let origin=sha(&a.digest);
            self.node(origin.clone(),"source",&a.digest,json!({"format":a.format,"bytes":a.bytes,"license":a.license}));
            self.edge(data,&origin,"local source");
        }
        for user in users{
            if user.starts_with("ui:"){self.edge("interface",key,&user)}
            else if user=="environment.sky"{self.edge("file:game.json",key,"environment sky")}
            else if user.starts_with("audio:"){self.edge("file:game.json",key,&user)}
            else if !p.scene.entities.iter().any(|e|e.id==user){self.edge("scene",key,&user)}
        }
        if a.format=="prototype"{
            for item in std::iter::once(&a.settings).chain(members(&a.settings["parts"])){
                if let Some(slot)=item.get("slot").and_then(Value::as_u64){
                    if let Some((name,_))=p.assets.iter().find(|(_,v)|v.format=="surface"&&v.settings["slot"]==slot){
                        self.edge(key,&asset(name),&format!("uses material slot {slot}"));
                    }
                }
            }
        }
    }
fn attach_build(&mut self,db:&Db,p:&Project,id:&str)->Result<()>{
        let dir=jobs::locate(db,id)?;
        let bytes=std::fs::read(project::local(&dir,"manifest.json")?)?;
        let manifest:Value=serde_json::from_slice(&bytes)?;
        ensure!(manifest["build"]==id,"wrong sealed manifest");
        let parent=&format!("build:{id}");
        self.node(parent.clone(),"build",&pack::sha(&bytes),json!({"algorithm":"sha256","build":id,"role":"sealed manifest"}));
        let files=manifest["files"].as_object().context("missing files")?;
        let c=|name:&str|format!("chunk:{id}/{name}");
        for (name,data) in files.iter().map(|(k,v)|(k.as_str(),v)).chain([("index.html",&manifest["entry"])]){
            let key=&c(name);
            self.node(key.clone(),"chunk",data.text("sha256")?,json!({"algorithm":"sha256","build":id,"path":data["path"],"logical":name,"bytes":data["bytes"],"startup":data["startup"]}));
            self.edge(parent,key,"sealed file entry");
            match name{
                "world.json"=>self.edge(key,"scene","runtime world and referenced asset metadata"),
                "orders.psbc"=>{
                    self.edge(key,&format!("script:{}",p.game.rules),"compiled entry module");
                    if let Some(plan)=p.game.play.as_ref().and_then(|cfg|cfg.sdk.as_ref()){
                        for name in plan.libraries.keys(){self.edge(key,&format!("library:{name}"),"linked library")}
                        for b in plan.behaviors.values(){self.edge(key,&format!("script:{}",b.script),"compiled behavior")}
                    }
                }
                "interface.pui"=>self.edge(key,"interface","layout, resources and interface code"),
                "index.html"=>self.edge(key,"file:game.json","document title and play mode"),
                "scenery.json" if world::levels::config(p).is_none()=>self.edge(key,"scene","placement, model index, light and shadow layout"),
                "levels.json"=>self.edge(key,"file:game.json","level catalog"),
                "credits.txt"=>for (key_id,a) in &p.assets{
                    if !assets::users(p,key_id).is_empty()&&(!crate::provenance::origins(a).is_empty()||a.settings.get("localCredits").is_some()){
                        self.edge(key,&asset(key_id),"credit and provenance")
                    }
                },
                _=>if let Some(k)=name.strip_prefix("audio/").and_then(|s|s.strip_suffix(".wav")){
                    self.edge(key,&asset(k),"audio samples")
                }
            }
        }
        if let Some(config)=world::levels::config(p){
            let layout=world::levels::Layout::new(p,config).map_err(anyhow::Error::msg)?;
            for name in config.scenes.keys(){
                let active=layout.project(p,config,name).map_err(anyhow::Error::msg)?;
                let prefix=crate::levels::prefix(config,name);
                let key=&format!("level:{name}");
                self.edge(&c(&format!("{prefix}scenery.json")),key,"level resident scene");
                for file in files.keys().filter_map(|k|k.strip_prefix(&prefix)).filter(|k|k.starts_with("scenery/foundation")){
                    self.edge(&c(&format!("{prefix}{file}")),key,"level resident geometry");
                }
                self.attach_scene(&dir,&active,id,&prefix,files)?;
            }
        }else{
            self.attach_scene(&dir,p,id,"",files)?;
        }
        Ok(())
    }
    fn attach_scene(&mut self,dir:&std::path::Path,p:&Project,id:&str,prefix:&str,files:&serde_json::Map<String,Value>)->Result<()>{
        let c=|name:&str|format!("chunk:{id}/{prefix}{name}");
        if let Some(k)=p.game.environment.sky.as_ref().and_then(|v|v.asset.as_ref()){
            self.edge(&c("world.sky"),&asset(k),"sky radiance");
            if files.contains_key(&format!("{prefix}background.sky")){
                self.edge(&c("background.sky"),&asset(k),"sky background");
                self.edge(&c("background.sky"),&c("world.sky"),"requires matching radiance packet");
            }
        }
        let scene_meta=files.get(&format!("{prefix}scenery.json")).context("missing scenery")?;
        let bytes=std::fs::read(project::local(&dir,scene_meta.text("path")?)?)?;
        ensure!(pack::sha(&bytes)==scene_meta["sha256"],"sealed scenery index was changed");
        let s:Value=serde_json::from_slice(&bytes)?;
        let base=&c("scenery/foundation.mesh");
        if let Some(clips)=s["pages"][0]["gas"].as_object(){
            for id in clips.keys(){
                self.edge(base,&asset(id),"resident gas clip");
                self.edge(&c("scenery.json"),&asset(id),"gas clip size and digest");
            }
        }
        let mut slots:Map<u64,Set<String>>=Map::new();
        for mat in members(&s["materials"]){
            let key=mat.text("id")?.split('/').next().unwrap();
            if p.assets.contains_key(key){
                slots.entry(mat["slot"].as_u64().context("expected map slot")?).or_default().insert(key.to_string());
            }
        }
        for model in members(&s["visuals"]["models"]){
            let name=model.text("source")?;
            if !p.assets.contains_key(name){continue}
            let key=asset(name);
            let own=members(&s["pages"]).flat_map(|pg|members(&pg["parts"])).find(|part|members(&part["models"]).any(|m|m==name));
            let own=own.and_then(|part|part["name"].as_str()).map(|file|c(&format!("scenery/{file}.mesh")));
            self.edge(own.as_ref().unwrap_or(base),&key,"resident model geometry");
            self.edge(&c("scenery.json"),&key,"skeleton, bounds and material bindings");
            if let Some(pg)=members(&s["pages"]).find(|pg|pg["id"]==model["detail"]["page"]){
                let path=format!("scenery/{}.mesh",pg.text("name")?);
                if files.contains_key(&format!("{prefix}{path}")){self.edge(&c(&path),&key,"detail LOD")}
            }
            for piece in members(&model["pieces"]){
                for field in ["texture","emissiveMap"]{
                    if let Some(slot)=piece["material"][field].as_u64(){slots.entry(slot).or_default().insert(name.into());}
                }
            }
        }
        for (slot,owners) in slots{
            for name in owners{
                for edge in [256,512,1024,2048]{
                    let path=format!("materials/{slot}-{edge}.mat");
                    if files.contains_key(&format!("{prefix}{path}")){
                        self.edge(&c(&path),&asset(&name),&format!("{edge}px cooked material, layer {slot}"));
                    }
                }
                let pages=format!("{prefix}materials/{slot}-v");
                for key in files.keys().filter(|k|k.starts_with(&pages)){
                    self.edge(&c(&key[prefix.len()..]),&asset(&name),&format!("virtual material page, layer {slot}"));
                }
                self.edge(&c("materials/coarse.mat"),&asset(&name),&format!("resident material layer {slot}"));
            }
        }
        for prototype in members(&s["prototypes"]){
            let name=prototype.text("name")?;
            if !p.assets.contains_key(name){continue}
            let key=&asset(name);
            let region=match prototype.opt("role").unwrap_or(""){"tree"|"pine"|"shrub"=>"canopy","arch"|"wall"|"ruin"=>"arcade","rock"=>"outcrops",_=>"imports"};
            self.edge(base,key,"resident instanced geometry");
            self.edge(&c(&format!("scenery/{region}.mesh")),key,"instanced detail geometry");
            for placement in members(&prototype["instances"]){
                if let Some(owner)=s["labels"].get(placement["tag"].to_string()).and_then(Value::as_str){
                    self.edge(&entity(owner),key,"resolved prototype instance")
                }
            }
        }
        for e in &p.scene.entities{
            let Some(prop)=&e.components.prop else{continue};
            if let Some(name)=prop.asset.as_ref().filter(|key|p.assets.get(*key).is_some_and(|a|a.format!="prototype")){
                self.edge(base,&asset(name),"placed mesh");
                self.edge(&c("scenery/imports.mesh"),&asset(name),"placed detail mesh");
            }
        }
        Ok(())
    }
    fn walk(&self,start:&str,users:bool,max:usize)->Result<Vec<Value>>{
        ensure!(self.nodes.contains_key(start),"unknown dependency ID {start}. Use dependencies.list or project.files");
        let mut seen=Set::from([start.to_owned()]);
        let mut queue=VecDeque::from([(start,0)]);
        let mut rows=vec![];
        let edges=if users{&self.outputs}else{&self.inputs};
        while let Some((here,depth))=queue.pop_front(){
            if depth>=max{continue}
            for (id,why) in edges.get(here).into_iter().flatten(){
                let Some(node)=self.nodes.get(id) else{continue};
                if seen.insert(id.clone()){
                    let mut row=node.clone();row["via"]=json!(here);row["reason"]=json!(why);
                    row["depth"]=json!(depth+1);
                    rows.push(row);
                    queue.push_back((id,depth+1));
                }
            }
        }
        Ok(rows)
    }
}
fn contains(v:&Value,id:&str)->bool{
    match v{
        Value::Array(arr)=>arr.iter().any(|v|contains(v,id)),
        Value::Object(obj)=>obj.values().any(|v|contains(v,id)),
        _=>v==id
    }
}
fn select(db:&Db,s:&Session,a:&Value)->Result<(String,Vec<String>)>{
    let rev=crate::runner::resolve(db,s,a)?;
    let mut stmt=db.sql.prepare("select id from builds where revision=? and (? is null or id=?) order by id")?;
    let ids=stmt.query_map(rusqlite::params![rev,a.opt("build"),a.opt("build")],|r|r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    Ok((rev,ids))
}
fn role(a:&Value,entry:&Value)->bool{
    a.opt("kind").is_none_or(|k|entry["kind"]==k)&&a.opt("role").is_none_or(|k|entry["role"]==k)
        &&a.opt("digest").is_none_or(|k|entry["digest"]==k)
        &&a.opt("query").is_none_or(|phrase|entry.to_string().to_lowercase().contains(&phrase.to_lowercase()))
}
fn comparison(db:&Db,a:&Value)->Result<Value>{
    let open=|key:&str|->Result<Value>{
        let id=a.text(key)?;
        let dir=jobs::locate(db,id)?;
        let mut manifest:Value=project::json_file(project::local(&dir,"manifest.json")?)?;
        manifest["files"]["index.html"]=manifest["entry"].clone();
        Ok(manifest["files"].take())
    };
    let l=open("before")?;let r=open("after")?;
    let mut counts=Map::<&str,usize>::new();
    let (mut bytes,mut same)=(0,0);
    let mut rows=vec![];
    for name in l.as_object().unwrap().keys().chain(r.as_object().unwrap().keys()).collect::<Set<_>>(){
        let (x,y)=(&l[name],&r[name]);
        let change=if x.is_null(){"added"}else if y.is_null(){"removed"}else if x["sha256"]==y["sha256"]{"reusable"}else{"changed"};
        let n=y["bytes"].as_u64().unwrap_or_default();bytes+=n;
        *counts.entry(change).or_default()+=1;
        if change=="reusable"{same+=n}
        if a.opt("status").is_some_and(|v|v!=change){continue}
        rows.push(json!({"logical":name,"status":change,"before":x["sha256"],"after":y["sha256"],"bytes":n}))
    }
    let bind=fingerprint(&(a["before"].clone(),&a["after"],&a["status"]));
    let mut out=page(rows,&bind,a)?;
    out["summary"]=json!({"files":counts,"before":a["before"],"after":a["after"],"algorithm":"sha256","reusableBytes":same,"totalBytes":bytes,"basis":"sealed delivery manifests"});
    Ok(out)
}
pub fn dispatch(db:&Db,s:&Session,op:&str,a:&Value)->Result<Value>{
    if op=="dependencies.compare"{return comparison(db,a)}
    let (rev,builds)=select(db,s,a)?;
    let p=store::read(&db.sql,&rev)?;
    let mut g=Graph::project(&p)?;
    if op!="project.files"{
        for id in &builds{g.attach_build(db,&p,id)?;}
    }
    let mut details=json!({});
    let mut rows=match op{
        "project.files"=>g.nodes.values().filter(|v|v["kind"]=="file").cloned().collect(),
        "dependencies.list"=>g.nodes.values().cloned().collect(),
        "dependencies.walk"|"dependencies.impact"=>{
            let id=a.text("id")?;
            let users=match a.opt("direction").unwrap_or("users"){"users"=>true,"inputs"=>false,_=>anyhow::bail!("choose users or inputs")};
            let impact=op=="dependencies.impact";
            ensure!(!impact||users,"impact follows users");
            let depth=if a.get("recursive")==Some(&Value::Bool(false)){1}else{a.int("depth",64)?as usize};
            ensure!((1..=128).contains(&depth),"1–128 dependency levels");
            let rows=g.walk(id,users,depth)?;
            details["root"]=g.nodes[id].clone();
            details["direction"]=json!(if users{"users"}else{"inputs"});
            if impact{
                let impacted:Set<_>=rows.iter().filter_map(|v|v.opt("id")).chain([id]).collect();
                let mut counts=Map::<String,usize>::new();let mut reusable=0u64;
                for (node,v) in &g.nodes{
                    if v["kind"]!="chunk"{continue}
                    let tag=if impacted.contains(node.as_str()){"recheck"}else if v["logical"]=="index.html"{"entryRebind"}else{"independent"};
                    *counts.entry(tag.to_string()).or_default()+=1;
                    if tag=="independent"{reusable+=v["bytes"].as_u64().unwrap_or_default();}
                }
                details["preview"]=json!({"counts":counts,"independentBytes":reusable,
                    "basis":"Dependency candidates at fixed layout and slot allocation. Confirm actual reuse by comparing sealed file digests.",
                    "proof":"dependencies.compare"});
            }
            rows
        }
        "dependencies.edges"=>{
            let id=a.text("id")?;
            ensure!(g.nodes.contains_key(id),"unknown dependency ID");
            let mut edges=vec![];
            for (map,dir) in [(&g.inputs,"inputs"),(&g.outputs,"users")]{
                for (other,reason)in map.get(id).into_iter().flatten(){
                    if let Some(v)=g.nodes.get(other){let mut row=v.clone();row["direction"]=json!(dir);row["reason"]=json!(reason);edges.push(row);}
                }
            }
            edges
        }
        _=>anyhow::bail!("unrecognized dependency operation")
    };
    rows.retain(|row|role(a,row));
    let args=crate::error::page_query(a,&[]);
    let graph_id=fingerprint(&(&rev,&builds,op,&args));
    let mut result=page(rows,&graph_id,a)?;
    result.as_object_mut().unwrap().extend(details.as_object().unwrap().clone());
    result["revision"]=json!(rev);result["builds"]=json!(builds);
    result["warnings"]=json!(g.warnings);result["basis"]=json!("canonical revision and sealed builds for that revision");
    Ok(result)
}
