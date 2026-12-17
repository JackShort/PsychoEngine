//! Semantic project changes. Normalize identity-bearing lists before diff or three-way merge.
use crate::error::{fault,small};
use anyhow::{Context,Result,ensure};
use serde_json::{Value,Map,json};
use std::collections::BTreeSet;
use world::Project;

fn normalized(p:&Project)->Result<Value>{
    let mut v=serde_json::to_value(p)?;
    for (section,name,ord) in [("game","armies","seating"),("scene","entities","entityOrder")]{
        let a=v[section][name].take();
        let mut map=Map::new();let mut order=Vec::new();
        for entry in a.as_array().context("expected an array of records")?{
            let id=entry["id"].as_str().context("missing record ID")?;
            order.push(id);
            ensure!(map.insert(id.to_string(),entry.clone()).is_none(),"duplicate ID {id}");
        }
        v[section][name]=Value::Object(map);v[section][ord]=json!(order);
    }Ok(v)
}
fn project(mut v:Value)->Result<Project>{
    for (section,name,ord) in [("game","armies","seating"),("scene","entities","entityOrder")]{
        let ids=v[section].as_object_mut().unwrap().remove(ord).context("order missing")?;
        let map=v[section][name].as_object_mut().context("records missing")?;
        let mut array=Vec::new();
        for id in ids.as_array().context("missing IDs")?{
            let k=id.as_str().context("invalid ID")?;
            array.push(map.remove(k).with_context(||format!("missing {k}"))?);
        }
        ensure!(map.is_empty(),"order must cover every record");
        v[section][name]=Value::Array(array);
    } Ok(serde_json::from_value(v)?)
}
fn path(root:&str,k:&str)->String{format!("{root}/{}",k.replace('~',"~0").replace('/',"~1"))}
fn changed(a:Option<&Value>,b:Option<&Value>,root:&str,rows:&mut Vec<Value>){
    if a==b{return}
    match(a,b){
        (Some(Value::Object(x)),Some(Value::Object(y)))=>{
            for key in x.keys().chain(y.keys()).collect::<BTreeSet<_>>(){
                changed(x.get(key),y.get(key),&path(root,key),rows);
            }
        },
        _=>rows.push(json!({"path":root,"kind":if a.is_none(){"add"}else if b.is_none(){"remove"}else{"replace"},"before":a.map(small),"after":b.map(small)})),
    }
}
pub fn diff(a:&Project,b:&Project)->Result<Vec<Value>>{
    let mut rows=vec![];changed(Some(&normalized(a)?),Some(&normalized(b)?),"",&mut rows);Ok(rows)
}
pub fn invalidated(a:&Project,b:&Project)->Result<Value>{
    let mut affected=BTreeSet::new();
    if a.simulation_id()!=b.simulation_id()||a.scripts.get(&a.game.rules)!=b.scripts.get(&b.game.rules){
        affected.extend(["rules","navigation","recordings"]);
    }
    for row in diff(a,b)?{
        let path=row["path"].as_str().unwrap();
        if path.starts_with("/routes/"){affected.insert("test");continue}
        if path.starts_with("/game/environment/"){affected.extend(["landscape","light","history"]);}
        if path.starts_with("/game/armies/"){affected.extend(["heraldry","hud"]);}
        if path.contains("/Light/")||path.ends_with("/Light"){affected.extend(["light","history"]);}
        else if path.starts_with("/scene/")||path.starts_with("/assets/"){affected.extend(["geometry","light","history"]);}
        if path=="/ui"||path.starts_with("/ui/"){affected.insert("interface");}
        if path.starts_with("/kits/"){affected.insert("registry");}
        if !path.starts_with("/scene/prefabs/"){affected.insert("package");}
    }
    Ok(json!(affected))
}
// Simultaneous append and delete of independent entities. Reordering pre-existing records
// is an explicit decision, so divergent order changes are never resolved by sorting IDs.
fn combine_order(base:&Value,left:&Value,right:&Value)->Option<Value>{
    let list=|v:&Value|->Option<Vec<String>>{v.as_array()?.iter().map(|id|id.as_str().map(str::to_string)).collect()};
    let b=list(base)?;let l=list(left)?;let r=list(right)?;
    for xs in [&l,&r]{
        if b.iter().filter(|s|xs.contains(*s)).ne(xs.iter().filter(|s|b.contains(*s))){return None}
    }
    let mut out:Vec<_>=b.iter().filter(|k|l.contains(k)&&r.contains(k)).collect();
    for xs in [&l,&r]{for k in xs{if !b.contains(k)&&!out.contains(&k){out.push(k)}}}
    Some(json!(out))
}
fn three(base:Option<&Value>,ours:Option<&Value>,theirs:Option<&Value>,root:&str,conflicts:&mut Vec<Value>)->Option<Value>{
    if ours==theirs||base==theirs{return ours.cloned()}
    if base==ours{return theirs.cloned()}
    if let(Some(Value::Object(b)),Some(Value::Object(l)),Some(Value::Object(r)))=(base,ours,theirs){
        let mut out=Map::new();
        for k in b.keys().chain(l.keys()).chain(r.keys()).collect::<BTreeSet<_>>(){
            if let Some(v)=three(b.get(k),l.get(k),r.get(k),&path(root,k),conflicts){out.insert(k.clone(),v);}
        }
        return Some(Value::Object(out))
    }
    if root=="/scene/entityOrder"{
        if let (Some(b),Some(l),Some(r))=(base,ours,theirs){
            if let Some(x)=combine_order(b,l,r){return Some(x)}
        }
    }
    conflicts.push(json!({"path":root,"base":base.map(small),"ours":ours.map(small),"theirs":theirs.map(small)}));
    ours.cloned()
}
pub fn merge(base:&Project,ours:&Project,theirs:&Project)->Result<Project>{
    let mut conflicts=vec![];
    let tree=three(Some(&normalized(base)?),Some(&normalized(ours)?),Some(&normalized(theirs)?),"",&mut conflicts);
    if !conflicts.is_empty(){
        let count=conflicts.len();conflicts.truncate(64);
        return fault("merge_conflict","Resolve changed fields explicitly and retry",json!({"conflicts":conflicts,"count":count,"retry":"read_then_rebase"}))
    }
    project(tree.context("merge removed entire project")?)
}

#[cfg(test)]mod tests{
 use super::*;
 #[test]fn concurrent_fields_and_undo(){
    let b=world::fixtures::example();let mut a=b.clone();let mut c=b.clone();
    a.scene.entities[0].name="Left".into();
    c.scene.entities[0].tags.push("Right".into());
    let both=merge(&b,&a,&c).unwrap();assert_eq!(diff(&b,&both).unwrap().len(),2);
    let inverse=merge(&a,&both,&b).unwrap();assert_eq!(inverse,c);
    c.scene.entities[0].name="Conflict".into();assert!(merge(&b,&a,&c).is_err());
    a.scene.entities.remove(0);assert!(merge(&b,&a,&c).is_err());
 }
 #[test]fn independent_insertions(){
    let b=world::fixtures::example();let mut a=b.clone();let mut c=b.clone();
    for (p,id) in [(&mut a,"added-left"),(&mut c,"added-right")]{
        let mut e=p.scene.entities.last().unwrap().clone();e.id=id.into();p.scene.entities.push(e)
    }
    let both=merge(&b,&a,&c).unwrap();assert_eq!(both.scene.entities.len(),b.scene.entities.len()+2);
 }
}
