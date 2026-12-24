//! Override paths use stable emitter/module IDs in place of array
//! indices. Input order remains significant. Only a private copy is edited.
use super::*;
const LIBRARY:&[(&str,&str)]=&[
    ("portal",include_str!("../../presets/portal.json")),
    ("waterfall",include_str!("../../presets/waterfall.json")),
    ("campfire",include_str!("../../presets/campfire.json")),
    ("cooling-sparks",include_str!("../../presets/cooling-sparks.json")),
    ("prism-fan",include_str!("../../presets/prism-fan.json")),
    ("leaves",include_str!("../../presets/leaves.json")),
    ("trail",include_str!("../../presets/trail.json")),
    ("wheel-spray",include_str!("../../presets/wheel-spray.json")),
];
pub(super) fn preset_names()->Vec<&'static str>{LIBRARY.iter().map(|r|r.0).collect()}
pub(super) fn preset(label:&str)->Check<Value>{
    let data=LIBRARY.iter().find(|r|r.0==label)
        .ok_or_else(||format!("unknown preset {label}"))?.1;
    serde_json::from_str(data).map_err(|e|e.to_string())
}
pub fn describe()->Value{
    json!({"schema":1,"plugin":"vfx","version":env!("CARGO_PKG_VERSION"),"stepHz":60,
        "units":{"distance":"m","velocity":"m/s","angular":"rad","space":"Y up","color":"linear RGBA or #rrggbb[aa]"},
        "presets":LIBRARY.iter().map(|r|r.0).collect::<Vec<_>>(),"shapes":["point","line","box","sphere","disc","cone","spline","mask","mesh"],
        "modules":["gravity","drag","speedLimit","attract","repel","vortex","orbit","curlNoise","wind","collide",
            "sizeOverLife","opacityOverLife","colorOverLife","stretchOverLife","custom","followSpline","vectorField","rotationOverLife","dragOverLife","temperatureOverLife"],
        "resources":{"kinds":["curve","gradient","spline","mesh","mask","vectorField","distanceField"],"pointLimitPerEmitter":32,
            "binding":"Use asset on an update or shape. It names a resource with type and data. External dependencies require a SHA-256 digest of canonical resource JSON."},
        "link":{"method":"compose","args":{"id":"grove","members":[{"id":"oak","preset":"leaves"},{"id":"fire","preset":"campfire"}]},
            "runtime":["start","startSet"],"selection":"pass member key as effect. Prefix parameters, emitters and programs with member ID and a dot"},
        "limits":{"slots":MAX_SLOTS,"defaultSlots":SLOTS,"emitters":EMITTERS,"instances":sim::INSTANCES,"programs":PROGRAMS,"curves":CURVES,"updatesPerEmitter":16,"combinedSpawnAndUpdateSteps":16,"params":16},
        "example":{"preset":"waterfall","seconds":4,"params":{"flow":2}},
        "patch":{"changes":[{"path":"emitters/spray/capacity","value":64}]},
        "source":"Pass args.effect, args.preset, or an input named source. Supply args.expected for a patch or variant."})
}
pub(super) fn read(files:&Files,k:&str)->Check<Value>{
    let data=files.get(k).ok_or_else(||format!("missing {k} input"))?;
    serde_json::from_slice(data).map_err(|e|format!("{k}: {e}"))
}
fn child<'a>(value:&'a mut Value,label:&str)->Option<&'a mut Value>{
    if let Value::Array(v)=value{
        if let Ok(i)=label.parse::<usize>(){return v.get_mut(i)}
        return v.iter_mut().find(|e|e["id"]==label)
    }
    value.get_mut(label)
}
pub(super) fn patch(doc:&mut Value,change:&Value)->Check<()>{
    fields(change,"path value expected remove")?;
    let path=string(change,"path")?;
    let mut parts=path.trim_start_matches('/').split('/').peekable();
    let mut here=doc;
    while let Some(step)=parts.next(){
        if step.is_empty(){return Err(format!("{path}: empty component"))}
        if parts.peek().is_none(){
            let old=child(here,step).map(|v|v.clone()).unwrap_or(Value::Null);
            if change.get("expected").is_some_and(|v|*v!=old){
                return Err(format!("{path}: override conflict with {}",brief(&old)))
            }
            if flag(change,"remove")?{
                if let Some(map)=here.as_object_mut(){map.remove(step).ok_or_else(||format!("{path}: no field to remove"))?;}
                else if let Some(list)=here.as_array_mut(){
                    let idx=list.iter().position(|a|a["id"]==step).ok_or_else(||format!("{path}: no item to remove"))?;
                    list.remove(idx);
                }else{return Err(format!("{path}: expected field or item name"))}
            }else{
                let value=change.get("value").ok_or("expected patch value")?.clone();
                if let Some(map)=here.as_object_mut(){map.insert(step.into(),value);}
                else if step=="-"{here.as_array_mut().ok_or("expected ordered list")?.push(value)}
                else{*child(here,step).ok_or_else(||format!("{path}: missing item"))?=value}
            }
            return Ok(())
        }
        here=child(here,step).ok_or_else(||format!("{path}: unknown {step}"))?;
    }
    Err("missing override path".into())
}
pub fn document(method:&str,a:&Value,files:&Files)->Check<Value>{
    if a.get("effect").is_some() as u8+a.get("preset").is_some() as u8+files.contains_key("source") as u8!=1{
        return Err("choose exactly one args.effect, args.preset, or source file".into())
    }
    let mut d=if let Some(v)=a.get("effect"){v.clone()}
        else if let Some(label)=a["preset"].as_str(){preset(label)?}
        else{read(files,"source")?};
    if d.get("format").is_some(){
        if d["format"]!="vfx.asset/1"||d["compatibility"]!="0.1"||d["digest"]!=digest(&d["effect"]){
            return Err("unsupported library format, version or dependency digest".into())
        }
        d=d["effect"].take();
    }
    obj(&d,"effect")?;
    d.as_object_mut().unwrap().entry("schema").or_insert(json!(1));
    let old=digest(&d);
    if a.get("expected").is_some_and(|v|*v!=old)||matches!(method,"patch"|"derive"|"flatten"|"rebase")&&a.get("expected").is_none(){
        return Err(format!("stale or missing effect digest. Expected {old}"))
    }
    if method=="flatten"{
        let obj=d.as_object_mut().unwrap();obj.remove("parent");obj.remove("overrides");
    }
    let changes=arr(a,"changes",usize::from(method=="patch"),128)?;
    if method=="derive"{
        let label=name(string(a,"id")?)?;
        let mut ancestors=d["parent"]["ancestors"].as_array().cloned().unwrap_or_default();
        ancestors.push(d["id"].clone());
        if ancestors.len()>16||ancestors.iter().any(|v|*v==label){return Err("cycle or excessive variant depth".into())}
        d["parent"]=json!({"id":d["id"],"digest":old,"ancestors":ancestors});
        d["id"]=json!(label);
        d["overrides"]=json!(changes);
    }
    if matches!(method,"rebase"|"flatten")&&!changes.is_empty(){return Err("apply other changes separately".into())}
    if method!="derive"&&d.get("parent").is_some(){
        let list=d["overrides"].as_array_mut().ok_or("malformed variant overrides")?;
        list.extend_from_slice(changes);
    }
    for c in changes{
        if matches!(string(c,"path")?.trim_start_matches('/').split('/').next(),Some("id"|"parent"|"overrides"|"schema")){
            return Err("use derive or flatten to change effect identity or ancestry".into())
        }
        patch(&mut d,c)?
    }
    inheritance::validate(&d)?;
    Ok(d)
}
pub fn package(doc:&Value,report:&Value)->Value{
    json!({"format":"vfx.asset/1","compatibility":"0.1","plugin":"vfx","effect":doc,"digest":report["digest"],
           "parameters":report["parameters"],"modules":report["modules"],"dependencies":doc["dependencies"],"resources":report["resources"],"members":report["members"],"graphics":report["graphics"]})
}
fn walk(path:&str,a:&Value,b:&Value,out:&mut Vec<Value>){
    if a==b||out.len()>=256{return}
    if let (Some(x),Some(y))=(a.as_object(),b.as_object()){
        for key in x.keys().chain(y.keys()).collect::<BTreeSet<_>>(){walk(&format!("{path}/{key}"),&a[key],&b[key],out)}
    }else if let (Some(x),Some(y))=(a.as_array(),b.as_array()){
        for i in 0..x.len().max(y.len()){
            walk(&format!("{path}/{}",a[i]["id"].as_str().map(str::to_owned).unwrap_or_else(||i.to_string())),&a[i],&b[i],out)
        }
    }else{out.push(json!({"path":path,"before":a,"after":b}))}
}
pub fn diff(doc:&Value,files:&Files)->Check<Value>{
    let mut out=vec![];
    let prev=read(files,"before")?;
    walk("",&canonical(&prev),&canonical(doc),&mut out);
    Ok(json!({"from":digest(&prev),"to":digest(doc),"entries":out,"limit":256,"possiblyTruncated":out.len()==256}))
}
pub fn check(report:&Value,a:&Value,files:&Files)->Check<Value>{
    let prev=read(files,"baseline")?;
    let x=&prev["measurement"];let y=&report["measurement"];
    if prev["schema"]!=report["schema"]||prev["id"]!=report["id"]||canonical(&x["conditions"])!=canonical(&y["conditions"]){
        return Err("incompatible effect, clock, backend or measurement conditions".into())
    }
    let mut tests=vec![];
    for rule in arr(a,"thresholds",1,64)?{
        let path=string(rule,"path")?;
        let read_value=|m:&Value|m.pointer(path).and_then(Value::as_f64).ok_or_else(||format!("unavailable metric {path}"));
        let before=read_value(x)?;
        let after=read_value(y)?;
        let max=num(rule,"maxDelta",0.,0.,1e9)?;
        tests.push(json!({"path":path,"before":before,"after":after,"maxDelta":max,"pass":(before-after).abs()<=max as f64}))
    }
    Ok(json!({"pass":tests.iter().all(|v|v["pass"]==true),"tests":tests,"before":prev["digest"]}))
}
