//! Three-way edits always work from immutable inputs. Local overrides are
//! replayed by semantic path, so inserting an emitter does not move an edit.
use super::*;
use super::assets::{read,patch};

fn at<'a>(v:&'a Value,path:&str)->Option<&'a Value>{
    let mut here=v;
    for key in path.trim_start_matches('/').split('/'){
        here=match here.as_array(){
            Some(a)=>match key.parse::<usize>(){
                Ok(i)=>a.get(i)?,
                Err(_)=>a.iter().find(|row|row["id"]==key)?,
            },
            None=>here.get(key)?
        };
    }
    Some(here)
}

fn entries(doc:&Value)->Check<Vec<Value>>{
    let mut list=arr(doc,"overrides",0,128)?.to_vec();
    for change in &mut list{
        let path=string(change,"path")?;
        let first=path.trim_start_matches('/').split('/').next().unwrap_or("");
        if matches!(first,""|"id"|"schema"|"overrides"|"parent"){return Err(format!("variant cannot override {path}"))}
        change.as_object_mut().unwrap().remove("expected");
    }
    Ok(list)
}

pub fn validate(doc:&Value)->Check<()>{
    if let Some(parent)=doc.get("parent"){
        fields(parent,"id digest ancestors")?;
        let rows=arr(parent,"ancestors",1,16)?;
        let mut seen=BTreeSet::new();
        seen.insert(string(doc,"id")?);
        for v in rows{
            let label=name(v.as_str().ok_or("invalid ancestor")?)?;
            if !seen.insert(label){return Err("cyclic parent IDs".into())}
        }
        if rows.last()!=Some(&parent["id"])||!valid_digest(&parent["digest"]){
            return Err("invalid parent ID or digest".into())
        }
        entries(doc)?;
    }else if doc.get("overrides").is_some(){return Err("overrides require a pinned parent".into())}
    Ok(())
}
fn valid_digest(v:&Value)->bool{
    v.as_str().is_some_and(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_hexdigit()))
}
fn starting_point(mut parent:Value,id:&Value)->Check<Value>{
    let mut ancestors=parent["parent"]["ancestors"].as_array().cloned().unwrap_or_default();
    ancestors.push(parent["id"].clone());
    let hash=digest(&parent);
    parent["parent"]=json!({"id":parent["id"],"digest":hash,"ancestors":ancestors});
    parent["id"]=id.clone();
    parent["overrides"]=json!([]);
    validate(&parent)?;
    Ok(parent)
}
fn value_info(v:Option<&Value>)->Value{
    if let Some(v)=v{json!({"value":brief(v),"hash":digest(v)})}else{json!({"missing":true})}
}
pub fn rebase(local:&Value,a:&Value,files:&Files)->Check<(Value,Value)>{
    validate(local)?;
    let before=read(files,"before")?;
    let incoming=read(files,"parent")?;
    if local["parent"]["digest"]!=digest(&before)||local["parent"]["id"]!=before["id"]{
        return Err("before must be the pinned parent document".into())
    }
    if a["parentDigest"]!=digest(&incoming)||incoming["id"]!=before["id"]{
        return Err("new parent ID or parentDigest mismatch".into())
    }
    lower::compile(&incoming)?;
    validate(&incoming)?;
    let mut replay=starting_point(before,&local["id"])?;
    let mut next=starting_point(incoming,&local["id"])?;
    let choices=a.get("resolutions").map(|x|obj(x,"resolutions")).transpose()?;
    let mut overrides=vec![];
    let mut conflicts=vec![];
    let mut blocked=false;
    let mut used=BTreeSet::new();
    let all=entries(local)?;
    for (i,c) in all.iter().enumerate(){
        let path=string(c,"path")?;
        let old=at(&replay,path).cloned();
        patch(&mut replay,c)?;
        let ours=at(&replay,path);
        let theirs=at(&next,path);
        let mut trial=next.clone();
        let applied=patch(&mut trial,c);
        let mut keep=true;
        let redundant=!path.ends_with("/-")&&ours==theirs;
        if redundant{
            keep=false;
        }else if old.as_ref()!=theirs||applied.is_err(){
            let key=i.to_string();
            let choice=choices.and_then(|v|v.get(&key)).and_then(Value::as_str);
            if choice.is_some(){used.insert(key);}
            conflicts.push(json!({"index":i,"path":path,"before":value_info(old.as_ref()),
                "incoming":value_info(theirs),"local":value_info(ours),"resolution":choice,
                "blockedBy":applied.as_ref().err()}));
            match choice{
                Some("parent")=>keep=false,
                Some("local")=>{if let Err(e)=applied{return Err(format!("cannot keep {path}: {e}"))}},
                None=>{blocked=true;keep=applied.is_ok()},
                _=>return Err("resolution must be local or parent".into())
            }
        }
        if keep{overrides.push(c.clone());next=trial}
    }
    replay["overrides"]=local["overrides"].clone();
    if replay!=*local{return Err("local fields differ from the pinned parent plus its overrides".into())}
    if choices.is_some_and(|v|v.len()!=used.len()){return Err("resolution targets an unknown conflict".into())}
    next["overrides"]=Value::Array(overrides);
    let report=json!({"applicable":!blocked,"conflicts":conflicts,"from":local["parent"]["digest"],
        "proposed":next["parent"]["digest"],"expected":a["expected"]});
    Ok((next,report))
}
