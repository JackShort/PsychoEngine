//! Semantic project changes. Normalize identity-bearing lists before diff or three-way merge.
use crate::error::{fault,small};
use anyhow::{Context,Result,ensure};
use serde_json::{Value,Map,json};
use std::collections::{BTreeSet,HashMap};
use world::{Entity,Project,Scene};

fn normalized(p:&Project)->Result<Value>{
    let mut v=serde_json::to_value(p)?;
    for (section,name,ord) in [("scene","entities","entityOrder")]{
        let a=v[section][name].take();
        let mut map=Map::new();let mut order=Vec::new();
        for entry in a.as_array().context("expected an array of records")?{
            let id=entry["id"].as_str().context("missing record ID")?;
            order.push(id);
            ensure!(map.insert(id.to_string(),entry.clone()).is_none(),"duplicate ID {id}");
        }
        v[section][name]=Value::Object(map);v[section][ord]=json!(order);
    }
    if let Some(instances)=v["scene"].get_mut("instances").and_then(Value::as_object_mut){
        for inst in instances.values_mut(){
            let mut set_map=Map::new();
            if let Some(arr)=inst.get("removed").and_then(Value::as_array){
                for item in arr{
                    if let Some(k)=item.as_str(){set_map.insert(k.to_string(),json!(true));}
                }
            }
            inst["removed"]=Value::Object(set_map);
            if inst.get("overrides").is_none(){inst["overrides"]=Value::Object(Map::new());}
        }
    }
    Ok(v)
}
fn project(mut v:Value)->Result<Project>{
    if let Some(instances)=v["scene"].get_mut("instances").and_then(Value::as_object_mut){
        for inst in instances.values_mut(){
            if let Some(obj)=inst.get("removed").and_then(Value::as_object){
                let mut keys:Vec<String>=obj.iter().filter(|(_,val)|val.as_bool().unwrap_or(false)).map(|(k,_)|k.clone()).collect();
                keys.sort();
                if keys.is_empty(){inst.as_object_mut().unwrap().remove("removed");}
                else{inst["removed"]=json!(keys);}
            }
            if inst.get("overrides").and_then(Value::as_object).is_some_and(Map::is_empty){
                inst.as_object_mut().unwrap().remove("overrides");
            }
        }
    }
    for (section,name,ord) in [("scene","entities","entityOrder")]{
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
    // Nearly all records of a large project are equal in both. Compare those
    // as they are, and spell out only the ones that differ.
    fn records(p:&Project)->Result<HashMap<&str,&Entity>>{
        let mut map=HashMap::with_capacity(p.scene.entities.len());
        for e in &p.scene.entities{ensure!(map.insert(&*e.id,e).is_none(),"duplicate ID {}",e.id);}
        Ok(map)
    }
    fn differing(p:&Project,entities:&HashMap<&str,&Entity>,other:&Project)->Project{
        let scene=&p.scene;
        Project{
            scene:Scene{
                entities:scene.entities.iter().filter(|e|entities.get(&*e.id)!=Some(e)).cloned().collect(),
                schema:scene.schema,scene:scene.scene.clone(),prefabs:scene.prefabs.clone(),prefab_trees:scene.prefab_trees.clone(),
                recipes:scene.recipes.clone(),instances:scene.instances.clone(),places:Default::default(),
            },
            assets:p.assets.iter().filter(|(k,v)|other.assets.get(*k)!=Some(v)).map(|(k,v)|(k.clone(),v.clone())).collect(),
            game:p.game.clone(),ui:p.ui.clone(),routes:p.routes.clone(),kits:p.kits.clone(),scripts:p.scripts.clone(),documents:p.documents.clone(),
            material_functions:p.material_functions.clone(),materials:p.materials.clone(),material_instances:p.material_instances.clone(),
        }
    }
    let (left,right)=(records(a)?,records(b)?);
    let mut x=normalized(&differing(a,&right,b))?;let mut y=normalized(&differing(b,&left,a))?;
    let order=|p:&Project|p.scene.entities.iter().map(|e|e.id.clone()).collect::<Vec<_>>();
    x["scene"]["entityOrder"]=json!(order(a));y["scene"]["entityOrder"]=json!(order(b));
    let mut rows=vec![];changed(Some(&x),Some(&y),"",&mut rows);Ok(rows)
}
/// What the change from `a` to `b` makes stale. `rows` is their `diff`.
pub fn invalidated(a:&Project,b:&Project,rows:&[Value])->Result<Value>{
    let mut affected=BTreeSet::new();
    if a.simulation_id()!=b.simulation_id()||a.scripts.get(&a.game.rules)!=b.scripts.get(&b.game.rules){
        affected.extend(["rules","navigation","recordings"]);
    }
    for row in rows{
        let path=row["path"].as_str().unwrap();
        if path.starts_with("/routes/"){affected.insert("test");continue}
        if path.starts_with("/game/environment/")||path.starts_with("/game/pluginConfigs/ocean"){affected.extend(["landscape","light","history"]);}
        if path.contains("/Light/")||path.ends_with("/Light"){affected.extend(["light","history"]);}
        else if path.starts_with("/scene/")||path.starts_with("/assets/"){affected.extend(["geometry","light","history"]);}
        if path.starts_with("/materials/")||path.starts_with("/materialInstances/")||path.starts_with("/materialFunctions/"){
            affected.extend(["materials","light","history"]);
        }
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
 #[test]fn nested_prefab_overrides_and_tombstones_three_way_merge(){
    let mut base=crate::project::template("blank").unwrap();
    crate::author::patch(&mut base,"scene.patch",&json!({"ops":[
        {"op":"prefab.define","prefab":"door","tree":{
            "children":{
                "left":{"at":[-0.5,1,0],"components":{"Visual":{"kind":"box","color":"#445566"}}},
                "lamp":{"at":[0,2,0],"components":{"Light":{"color":"#ffffff","lumens":100,"radius":4}}},
                "badge":{"at":[0,1.4,0],"components":{"Visual":{"kind":"box","color":"#aaaaaa"}}},
                "plaque":{"at":[0,1.0,0],"components":{"Visual":{"kind":"box","color":"#bbbbbb"}}}
            }
        }},
        {"op":"prefab.instantiate","prefab":"door","id":"door_a","at":[2,0,0]}
    ]})).unwrap();
    let mut ours=base.clone();
    crate::author::patch(&mut ours,"scene.patch",&json!({"ops":[
        {"op":"set","entity":"door_a--left","component":"Visual","field":"color","value":"#112233"},
        {"op":"remove","entity":"door_a--badge"}
    ]})).unwrap();
    let mut theirs=base.clone();
    crate::author::patch(&mut theirs,"scene.patch",&json!({"ops":[
        {"op":"set","entity":"door_a--lamp","component":"Light","field":"lumens","value":220},
        {"op":"remove","entity":"door_a--plaque"}
    ]})).unwrap();
    let rows=diff(&base,&ours).unwrap();
    assert!(rows.iter().any(|r|r["path"].as_str().unwrap_or("").contains("/scene/instances/door_a/removed/badge")));
    let merged=merge(&base,&ours,&theirs).unwrap();
    assert!(merged.validate().is_ok(), "{:?}", merged.issues());
    assert_eq!(merged.by_id("door_a--left").unwrap().components.visual.as_ref().unwrap().color,"#112233");
    assert_eq!(merged.by_id("door_a--lamp").unwrap().components.light.as_ref().unwrap().lumens,220.);
    assert!(merged.by_id("door_a--badge").is_none());
    assert!(merged.by_id("door_a--plaque").is_none());
    let inst=&merged.scene.instances["door_a"];
    assert_eq!(inst.removed,BTreeSet::from(["badge".to_string(),"plaque".to_string()]));
    assert_eq!(inst.overrides["left"]["Visual"]["color"],"#112233");
    assert_eq!(inst.overrides["lamp"]["Light"]["lumens"],220.0);
    // Conflicting edits on the same child light color produce a merge conflict.
    let mut conflict_l=base.clone();
    let mut conflict_r=base.clone();
    crate::author::patch(&mut conflict_l,"scene.patch",&json!({"ops":[{"op":"set","entity":"door_a--lamp","component":"Light","field":"color","value":"#ff0000"}]})).unwrap();
    crate::author::patch(&mut conflict_r,"scene.patch",&json!({"ops":[{"op":"set","entity":"door_a--lamp","component":"Light","field":"color","value":"#0000ff"}]})).unwrap();
    let err=merge(&base,&conflict_l,&conflict_r).unwrap_err();
    assert!(format!("{err:#}").contains("merge_conflict"),"{err:#}");
 }
}
