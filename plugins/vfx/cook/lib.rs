//! Package authoring entry point. Compiles immutable particle plans using
//! the same fixed-step code used by the simulation-v2 runtime.
#![allow(dead_code)]
#[path="../../../sdk/authoring/mod.rs"] mod host;
#[path="../modules/runtime.rs"] mod ir;
#[path="../modules/compiler.rs"] mod compiler;
#[path="../plan.rs"] mod plan;
#[path="../sim/mod.rs"] mod sim;
use host::{Files,Product,Reply};
use serde_json::{json,Value};
use sha2::{Sha256,Digest};
use std::collections::{BTreeMap,BTreeSet};
use plan::*;
mod fields;
use fields::*;
mod lower;
mod resolve;
mod graphics;
mod surfaces;
mod presentation;
mod grid;
mod visibility;
mod library;
mod behavior;
mod birth;
mod response;
mod signals;
mod assets;
mod guide;
mod inheritance;
mod appearance;
mod observe;
mod sheet;
mod profile;
mod explain;
#[path="../bake/tool.rs"] mod bake;
type Check<T>=Result<T,String>;
const JSON:&str="application/json";
const RAW:&str="application/octet-stream";
fn projection()->Value{
    serde_json::from_str(include_str!("graph.json")).expect("versioned VFX graph")
}
fn digest(v:&Value)->String{format!("{:x}",Sha256::digest(serde_json::to_vec(v).unwrap()))}
fn key(s:&str)->u32{s.bytes().fold(2166136261,|a,c|(a^u32::from(c)).wrapping_mul(16777619))}
struct System{
    surfaces:BTreeMap<usize,surfaces::Filter>,
    display:BTreeMap<usize,ir::Program>,
    grids:BTreeMap<usize,grid::Grid>,
    variants:resolve::Variants,
    plan:Box<Plan>,usage:BTreeMap<String,Value>,resources:Vec<Value>,members:Vec<Value>,definitions:Value,params:BTreeMap<String,u32>,names:Vec<String>,
    programs:BTreeMap<String,u32>,modules:Vec<Value>,info:Vec<Value>,curves:Vec<Value>,
    warnings:Vec<Value>,slots:u32,
}
impl System{
    fn member(&self,a:&Value)->Check<(u32,u32)>{
        Ok(if self.members.is_empty(){
        if a.get("member").is_some(){return Err("member requires a linked effect library".into())}
        (0,self.plan.seed)
    }else{
        let member=string(a,"member")?;
        let row=self.members.iter().find(|r|r["id"]==member).ok_or_else(||format!("unknown effect member {member}"))?;
        (key(member),uint(row,"seed",0,0,u32::MAX)?)
    })
    }
    fn lookup(&self,name:&str)->Check<u32>{
        self.params.get(name).copied().map(|v|v+1).ok_or_else(||format!("undeclared parameter {name:?}"))
    }
    fn emitter(&self,id:&str)->Check<u32>{
        self.names.iter().position(|s|s==id).map(|v|v as u32)
            .ok_or_else(||format!("unknown child emitter {id:?}"))
    }
    fn data(&self)->Vec<u8>{
        self.plan.encoded().to_vec()
    }
    fn report(&self,doc:&Value)->Value{
        let params=self.params.iter().map(|(name,i)|{
            let p=self.plan.params[*i as usize];
            let mut row=json!({"id":name,"key":p.key,"slot":i,"default":p.default,"min":p.min,"max":p.max,
                "unit":self.definitions[name]["unit"],"binding":self.definitions[name].get("binding").cloned().unwrap_or(json!("manual")),
                "changes":self.usage.get(name),"effect":self.plan.param_members[*i as usize],"declaration":self.definitions[name]});
            if named(p.kind){
                row["choices"]=Value::Array(self.plan.names(*i as usize).iter().enumerate().map(|(ordinal,tag)|json!({
                    "name":self.definitions[name]["values"][ordinal],"key":tag[0],"ordinal":ordinal
                })).collect());
            }
            row
        }).collect::<Vec<_>>();
        let mut warnings=self.warnings.clone();
        let mut upper=0u32;
        let mut casts=BTreeMap::new();
        for (i,label) in self.names.iter().enumerate(){
            let e=&self.plan.emitters[i];
            let n=e.modules[..e.module_count as usize].iter()
                .filter(|m|m.op==op::COLLIDE && m.mode&SCENE!=0).count() as u32;
            if n!=0{upper+=n*e.capacity;casts.insert(label,n*e.capacity);}
        }
        if upper>sim::MAX_CASTS {
            warnings.push(json!({"rule":"scene.castLimit","path":"emitters",
                "upperBound":upper,"perTick":sim::MAX_CASTS,
                "basis":"occupied pool slots × scene contact modules, shared across instances",
                "measure":"Inspect stats.sceneCasts and stats.castLimited for each emitter."}));
        }
        // Only the host knows about other consumers and mutable input epochs.
        // Preserve the conservative pass list and label this input's eligibility.
        let mut graph=projection();
        let bound=!self.surfaces.is_empty();
        graph["selection"]=json!({"product":"surfaces","bound":bound,
            "materialIdBytesPerPixelIfSpecialized":if bound {4} else {0},
            "scope":"One compiled input. See renderer allocations for actual shared scene images."});
        json!({"id":doc["id"],"schema":1,"digest":digest(doc),"seed":self.plan.seed,"key":self.plan.key,
        "seedPolicy":doc.get("seedPolicy").cloned().unwrap_or(json!("instance")),
        "quality":doc.get("quality").cloned().unwrap_or(json!("adaptive")),"declaredBounds":doc["bounds"],
        "stepHz":60,"units":{"distance":"m","time":"s","color":"linear","up":"+Y"},
        "resources":self.resources,"members":self.members,"planVersion":self.plan.version(),"integrator":"semi-implicit Euler","slots":self.slots,"slotLimit":SLOTS,"budget":{
            "graph":graph,"instances":sim::INSTANCES,"stateBytes":size_of::<sim::State>(),"configBytes":self.plan.encoded_len(),
            "channelBytes":SLOTS*64,"activeBytes":self.slots*64,"events":sim::EVENT_GROUPS,
            "birthsPerTick":sim::BIRTH_BUDGET,"spawnProgramCreditsPerTick":sim::SPAWN_CREDITS,"drawSlots":SLOTS,
            "sceneCasts":{"upperBound":upper,"perTick":sim::MAX_CASTS,"byEmitter":casts}},
        "emitters":self.info,"parameters":params,"modules":self.modules,"curves":self.curves,"warnings":warnings})
    }
}
fn json_file(name:&str,v:&Value)->Product{
    Product::new(name,JSON,serde_json::to_vec(v).unwrap())
}
fn execute(method:&str,args:&Value,files:&Files)->Reply{
    if method=="resource"{return resolve::resource(args,files)}
    if method=="describe"{return Ok((guide::describe(args)?,vec![]))}
    if method=="list"{return Ok((assets::describe(),vec![]))}
    let mut doc=if method=="compose"{library::compose(args,files)?}else{assets::document(method,args,files)?};
    let mut revision=None;
    if method=="rebase"{
        let (merged,decision)=inheritance::rebase(&doc,args,files)?;
        if decision["applicable"]!=true{return Ok((json!({"id":doc["id"],"digest":digest(&doc),"merge":decision}),vec![]))}
        doc=merged;
        revision=Some(decision);
    }
    resolve::include(&mut doc,files)?;
    let mut system=lower::compile(&doc).map_err(|e|format!("effect {}: {e}",doc["id"]))?;
    let mut report=system.report(&doc);
    if method=="visibility" { visibility::select(&mut system,args,&mut report)?; }
    let mut products=vec![json_file("source",&doc),Product::new("config",RAW,system.data())];
    graphics::compile(&doc,files,&mut report,&mut products)?;
    presentation::product(&system,&mut report,&mut products);
    surfaces::product(&system,&mut report,&mut products);
    match method{
        "compose"|"create"|"validate"|"derive"|"patch"|"flatten"=>{},
        "read"=>report["source"]=doc.clone(),
        "sample"=>report["samples"]=observe::sample(&system,args)?,
        "previewDisplay"=>report["displaySample"]=presentation::sample(&system,args)?,
        "previewBirth"=>report["birthSample"]=birth::sample(&system,args)?,
        "inspect"=>report["query"]=profile::request(&system,args)?,
        "profile"=>report["diagnostics"]=profile::read(&system,args)?,
        "explain" if args.get("observation").is_some()=>{
            let d=profile::read(&system,args)?;
            report["explanation"]=explain::observed(&system,args,&d)?;
            report["diagnostics"]=d;
        },
        "rebase"=>report["merge"]=revision.unwrap(),
        "report"|"explain"|"baseline"|"check"=>{
            report["measurement"]=observe::measure(&system,args)?;
            if method=="baseline"{products.push(json_file("baseline",&report))}
            if method=="check"{report["comparison"]=assets::check(&report,args,files)?}
        },
        "bake"|"clip"=>bake::execute(method,args,files,&doc,&system,&mut report,&mut products)?,
        "sheet"|"visibility"=>report["preview"]=sheet::schedule(&system,args)?,
        "diff"=>report["changes"]=assets::diff(&doc,files)?,
        "publish"=>products.push(json_file("asset",&assets::package(&doc,&report))),
        _=>return Err(format!("unknown authoring method {method}"))
    }
    Ok((report,products))
}

#[cfg(target_arch="wasm32")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cook(ptr:u32,n:u32)->u64{unsafe{host::run(ptr,n,execute)}}
#[cfg(test)]mod tests;

#[cfg(test)]mod signal_tests;
#[cfg(test)]mod choice_tests;
#[cfg(test)]mod presentation_tests;
#[cfg(test)]mod grid_tests;
#[cfg(test)]mod visibility_tests;
#[cfg(test)]mod birth_tests;
#[cfg(test)]mod response_tests;
#[cfg(test)]mod surface_tests;
#[cfg(test)]mod force_tests;
