//! Source operations never modify a live simulation. Each batch is validated as a unit.
use crate::error::{id,fault,Args,page};
use anyhow::{Result,ensure,bail,Context};
use serde::{Serialize,de::DeserializeOwned};
use serde_json::{json,Value};
use std::collections::{BTreeMap,BTreeSet};
use world::{Project,Entity,Components,Instance,Transform};

fn overlay(dst:&mut Value,source:&Value){
    if let (Some(a),Some(b))=(dst.as_object_mut(),source.as_object()){
        for(k,v)in b{
            if let Some(d)=a.get_mut(k){overlay(d,v)}else{a.insert(k.clone(),v.clone());}
        }
    }else{*dst=source.clone()}
}
// Apply explicit instance overrides over a refreshed definition, including field deletion.
fn refresh(base:&Value,current:&Value,next:&Value)->Value{
    if current==base{return next.clone()}
    if let (Some(b),Some(c),Some(n))=(base.as_object(),current.as_object(),next.as_object()){
        let mut out=n.clone();
        for k in b.keys().chain(c.keys()).collect::<BTreeSet<_>>(){
            if c.get(k)==b.get(k){continue}
            let Some(v)=c.get(k)else{out.remove(k);continue};
            let x=match (b.get(k),n.get(k)){(Some(before),Some(after))=>refresh(before,v,after),_=>v.clone()};
            out.insert(k.clone(),x);
        }
        Value::Object(out)
    }else{current.clone()}
}
fn modify<T:Serialize+DeserializeOwned>(v:&mut T, f:impl FnOnce(&mut Value)->Result<()>)->Result<()>{
    let mut x=serde_json::to_value(&*v)?;
    f(&mut x)?;
    *v=serde_json::from_value(x)?;
    Ok(())
}
fn assign(target:&mut Value,op:&Value)->Result<()>{
    let value=op.get("value").context("missing value")?;
    let field=op.text("field")?;
    let mut ptr=target;
    let names=field.split('.').collect::<Vec<_>>();
    ensure!(names.len()<=10&&names.iter().all(|s|!s.is_empty()),"invalid field path");
    for (i,name) in names.iter().enumerate(){
        let field=if ptr.is_array(){
            let idx=name.parse::<usize>()?;
            ptr.get_mut(idx).context("array index out of range")?
        }else{
            let obj=ptr.as_object_mut().context("expected object field")?;
            if i+1<names.len(){obj.get_mut(*name).context("missing field")?}else{obj.entry(*name).or_insert(Value::Null)}
        };
        ptr=field;
    }
    *ptr=value.clone();Ok(())
}
fn entity<'a>(p:&'a mut Project,k:&str)->Result<&'a mut Entity>{
    p.scene.entities.iter_mut().find(|e|e.id==k).with_context(||format!("unknown entity {k}"))
}
fn add(p:&mut Project,e:Entity)->Result<()>{
    ensure!(p.scene.entities.len()<16384,"entity budget exceeded");
    id(&e.id)?;ensure!(p.by_id(&e.id).is_none(),"entity already exists: {}",e.id);
    p.scene.entities.push(e);Ok(())
}
fn make_entity(op:&Value, mut components:Components)->Result<Entity>{
    let name=id(op.text("id")?)?;
    if let Some(v)=op.get("components"){modify(&mut components,|target|{overlay(target,v);Ok(())})?}
    if let Some(v)=op.get("at"){components.transform.translation=serde_json::from_value(v.clone())?}
    Ok(Entity{id:name.into(),name:op.opt("name").unwrap_or(name).into(),components,
        parent:op.opt("parent").map(String::from),tags:op.get("tags").map(|v|serde_json::from_value(v.clone())).transpose()?.unwrap_or_default()})
}
fn prefab(p:&mut Project,op:&Value)->Result<Value>{
    let key=id(op.text("prefab")?)?;
    match op.text("op")?{
        "prefab.define"=>{
            let src:Components=if let Some(from)=op.opt("entity"){entity(p,from)?.components.clone()}else{serde_json::from_value(op["components"].clone())?};
            p.scene.prefabs.insert(key.into(),src.clone());
            let mut changed=vec![];
            for (id,binding)in &mut p.scene.instances{
                if binding.prefab!=key{continue}
                let instance=p.scene.entities.iter_mut().find(|e|e.id==*id).context("lost prefab instance")?;
                let merged=refresh(&json!(binding.original),&json!(instance.components),&json!(src));
                instance.components=serde_json::from_value(merged)?;
                binding.original=src.clone();changed.push(id);
            }
            Ok(json!({"prefab":key,"updated":changed}))
        }
        "prefab.pool"=>{
            let count=op.int("count",1)?;
            ensure!((1..=512).contains(&count),"prefab pool capacity must be 1..512");
            let original=p.scene.prefabs.get(key).context("unknown prefab")?.clone();
            let prefix=op.opt("prefix").unwrap_or(key);
            let mut ids=vec![];
            for i in 0..count{
                let id=format!("{prefix}--{i:03}");
                let mut req=op.clone();req["id"]=json!(id);
                let mut e=make_entity(&req,original.clone())?;
                ensure!(e.parent.is_none(),"pooled actors must be roots");
                e.components.driver.get_or_insert_default().pool=Some(key.into());
                add(p,e)?;
                p.scene.instances.insert(id.clone(),Instance{prefab:key.into(),original:original.clone()});
                ids.push(id);
            }
            Ok(json!({"prefab":key,"slots":ids}))
        }
        "prefab.instantiate"=>{
            let original=p.scene.prefabs.get(key).context("unknown prefab")?.clone();
            let new=make_entity(op,original.clone())?;let stable=new.id.clone();
            add(p,new)?;
            p.scene.instances.insert(stable.clone(),Instance{prefab:key.into(),original});
            Ok(json!({"prefab":key,"entity":stable}))
        }
        "prefab.remove"=>{
            ensure!(p.scene.prefabs.remove(key).is_some(),"unknown prefab");Ok(json!({"removed":key}))
        }
        _=>bail!("unknown prefab operation")
    }
}
fn generate(p:&mut Project,op:&Value)->Result<Value>{
    let layer=id(op.text("recipe")?)?;
    p.game.terrain().validate().map_err(anyhow::Error::msg)?;
    ensure!(layer.len()<=60,"generator ID too long");
    let old=p.scene.recipes.get(layer).cloned().unwrap_or_else(||json!({}));
    ensure!(!matches!(old.opt("kind"),Some("geometry"|"terrainStack"|"instances")),"recipe belongs to the geometry tools");
    let mut spec=old.get("spec").cloned().unwrap_or_else(||json!({}));
    for name in ["count","bounds","seed","kind","prefab","tint","scale","clearRoads","tags"]{
        if let Some(v)=op.get(name){spec[name]=v.clone()}
    }
    let count=spec.int("count",16)?;let seed=spec.int("seed",42)?;
    ensure!(count<=1024,"generator emits at most 1024 objects");
    let [x0,z0,x1,z1]:[f32;4]=serde_json::from_value(spec["bounds"].clone()).context("bounds are [minX,minZ,maxX,maxZ]")?;
    ensure!(x1>x0&&z1>z0,"invalid bounds");
    let range:[f32;2]=if spec.get("scale").is_some(){serde_json::from_value(spec["scale"].clone())?}else{[0.8,1.25]};
    ensure!(range[0]>0.&&range[0]<=range[1],"invalid scale bounds");
    let mut template=Components::default();
    if let Some(name)=spec.opt("prefab"){
        template=p.scene.prefabs.get(name).context("unknown prefab")?.clone();
        ensure!(template.formation.is_none(),"scatter accepts scenery prefabs");
    }else{
        template.prop=Some(world::Prop{kind:spec.opt("kind").unwrap_or("tree").into(),tint:spec.opt("tint").unwrap_or("#ffffff").into(),..Default::default()});
    }
    let mut prior:BTreeMap<String,Value>=serde_json::from_value(old.get("originals").cloned().unwrap_or_else(||json!({})))?;
    let mut next=BTreeMap::new();let mut pending=BTreeSet::new();let mut suppressed=vec![];let mut updated=0;
    let mut tags:Vec<String>=spec.get("tags").map(|v|serde_json::from_value(v.clone())).transpose()?.unwrap_or_default();
    tags.push(layer.into());
    for i in 0..count{
        let stable=format!("{layer}--{i}");
        let key=world::mix(seed.wrapping_add(i.wrapping_mul(73856093)));
        let u=|k:u32|(world::mix(key^k)>>8)as f32/16_777_216.;
        let mut v=template.clone();
        let x=x0+u(1)*(x1-x0);let z=z0+u(2)*(z1-z0);
        let t=p.game.terrain();
        if spec.flag("clearRoads")&&(t.road(x,z)<1.16||t.bank(x,z,p.game.environment.water_y)<0.1){continue}
        v.transform=Transform::at(x,0.,z).with_yaw(u(3)*std::f32::consts::TAU);
        v.transform.scale=[range[0]+u(4)*(range[1]-range[0]);3];
        if let Some(prop)=v.prop.as_mut(){prop.variant=key%100;}
        let e=Entity{id:stable.clone(),name:format!("{layer} {}",i+1),tags:tags.clone(),parent:None,components:v};
        let generated=json!(e);
        if let Some(before)=prior.remove(&stable){
            if let Some(current)=p.scene.entities.iter_mut().find(|e|e.id==stable){
                *current=serde_json::from_value(refresh(&before,&json!(current),&generated))?;updated+=1;
            }else if op.flag("restoreRemoved"){add(p,e)?}
            else{suppressed.push(stable.clone());}
        }else{add(p,e)?}
        next.insert(stable,generated);
    }
    for (k,before) in prior{
        if let Some(current)=p.by_id(&k){
            if json!(current)==before{p.scene.entities.retain(|e|e.id!=k);continue}
            pending.insert(k.clone());
        }
        // Keep tombstones for suppressed IDs, even if the recipe shrinks temporarily.
        next.insert(k,before);
    }
    let report=json!({"recipe":layer,"requested":count,"updated":updated,"suppressed":suppressed,"orphans":pending,"version":1});
    p.scene.recipes.insert(layer.into(),json!({"spec":spec,"originals":next,"status":report}));
    Ok(report)
}
fn apply(p:&mut Project,op:&Value)->Result<Value>{
    let key=op.text("op")?;
    let terrain_before=crate::geometry::terrain_before(p,key,op);
    match key{
        "create"=>add(p,make_entity(op,Components::default())?)?,
        "remove"=>{
            let k=op.text("entity")?;
            ensure!(p.by_id(k).is_some(),"unknown entity {k}");
            let mut remove=BTreeSet::from([k.to_string()]);
            if op.flag("recursive"){
                for _ in 0..32{
                    let n=remove.len();
                    for e in &p.scene.entities{if e.parent.as_ref().is_some_and(|s|remove.contains(s)){remove.insert(e.id.clone());}}
                    if n==remove.len(){break}
                }
            }
            p.scene.entities.retain(|e|!remove.contains(&e.id));
            p.scene.instances.retain(|k,_|!remove.contains(k));
            return Ok(json!({"removed":remove}))
        }
        "duplicate"=>{
            let k=op.text("entity")?;let new=id(op.text("id")?)?;
            let mut mapping=BTreeMap::from([(k.to_string(),new.to_string())]);
            if op.flag("recursive"){
                for _ in 0..32{
                    let n=mapping.len();
                    for e in &p.scene.entities{
                        if !mapping.contains_key(&e.id)&&e.parent.as_ref().is_some_and(|s|mapping.contains_key(s)){
                            mapping.insert(e.id.clone(),format!("e_{}",&world::fingerprint(&(new,&e.id))[..32]));
                        }
                    }
                    if n==mapping.len(){break}
                }
            }
            for (from,to) in &mapping{
                let mut e=entity(p,from)?.clone();e.id=to.clone();
                if from==k{
                    e.name=op.opt("name").unwrap_or(&e.name).into();
                    if let Some(at)=op.get("at"){e.components.transform.translation=serde_json::from_value(at.clone())?}
                }else{e.parent=e.parent.as_ref().and_then(|id|mapping.get(id)).cloned();}
                add(p,e)?;
                if let Some(old)=p.scene.instances.get(from).cloned(){p.scene.instances.insert(to.clone(),old);}
            }
            return Ok(json!({"created":mapping}))
        }
        "rename"=>entity(p,op.text("entity")?)?.name=op.text("name")?.into(),
        "tags"=>entity(p,op.text("entity")?)?.tags=serde_json::from_value(op["tags"].clone())?,
        "reparent"=>{
            let name=op.text("entity")?;
            let parent=op.opt("parent");
            if op.flag("preserveWorld"){
                let e=p.by_id(name).context("unknown entity")?;
                p.validate().map_err(anyhow::Error::msg)?;
                let m=art::scene::entity_matrix(p,e);
                let next=match parent{
                    Some(k)=>art::scene::entity_matrix(p,p.by_id(k).context("unknown parent")?).inverse()*m,
                    None=>m
                };
                let (scale,q,mut t)=next.to_scale_rotation_translation();
                if parent.is_none(){t.y-=p.game.terrain().height(t.x,t.z)}
                entity(p,name)?.components.transform=Transform{translation:t.to_array(),rotation:q.to_array(),scale:scale.to_array()};
            }
            entity(p,name)?.parent=parent.map(str::to_string);
        },
        "set"|"component.set"|"component.remove"=>{
            let host=entity(p,op.text("entity")?)?;
            let name=op.text("component")?;
            let custom=name.contains('.')&&name!="battle.Formation";
            modify(&mut host.components,|tree|{
                let root=if custom{
                    if tree.get("Custom").is_none(){tree["Custom"]=json!({})}
                    &mut tree["Custom"]
                }else{tree};
                if key=="set"{assign(root.get_mut(name).context("missing component")?,op)?}
                else if key=="component.set"{root[name]=op.get("value").context("missing value")?.clone()}
                else{ensure!(name!="Transform"&&root.as_object_mut().context("component record")?.remove(name).is_some(),"component missing or required")}
                Ok(())
            })?;
        },
        "terrain.configure"=>{
            let value=op.get("value").context("provide a terrain value")?;
            let mut t:world::Terrain=serde_json::from_value(value.clone())?;
            if t.legacy()&&value.get("water").is_none(){t.water=world::Water::River}
            t.validate().map_err(anyhow::Error::msg)?;
            p.game.terrain=Some(t);
        }
        "terrain.brush"|"terrain.path"=>{
            let t=p.game.terrain.as_mut().context("configure the terrain first")?;
            let v=op.get("value").context("missing terrain edit")?.clone();
            if key=="terrain.brush"{t.brushes.push(serde_json::from_value(v)?)}
            else{t.paths.push(serde_json::from_value(v)?)}
            t.validate().map_err(anyhow::Error::msg)?;
        }
        "ui.set"=>{crate::ui::set(p,op)?;},
        "game.set"=>{
            ensure!(op.text("field")?.split('.').next()!=Some("nativeExtensions"),"use native.install or native.remove to manage native pins");
            ensure!(op.text("field")?.split('.').next()!=Some("packageLock"),"use engine plugin install, update, remove or rollback to manage packageLock");
            ensure!(!matches!(op.text("field")?,"id"|"schema"),"project identity and schema need explicit migration");
            let mut next=serde_json::to_value(&p.game)?;
            assign(&mut next,op)?;
            if matches!(op.text("field")?.split('.').next(),Some("play"|"passive")){
                crate::packages::numbers::exact_pins(&p.game,&mut next)?;
            }
            p.game=serde_json::from_value(next)?;
        },
        "army.set"=>{
            let seat=p.side(op.text("army")?).context("unknown army")?;
            ensure!(op.text("field")?!="id","army identity is immutable");modify(&mut p.game.armies[seat],|v|assign(v,op))?
        },
        "script.set"=>{
            let source=op.text("source")?;
            ensure!(source.len()<=65536,"script exceeds 64 KiB");
            p.scripts.insert(id(op.text("id")?)?.into(),source.to_string());
        },
        "script.remove"=>ensure!(p.scripts.remove(op.text("id")?).is_some(),"unknown script"),
        "route.set"=>{
            let id=id(op.text("id")?)?;
            let mut route=op["route"].clone();
            ensure!(route.is_object(),"expected route data");
            route["id"]=json!(id);
            p.routes.insert(id.into(),route);
        }
        "route.remove"=>ensure!(p.routes.remove(op.text("id")?).is_some(),"unknown route"),
        "prefab.detach"=>ensure!(p.scene.instances.remove(op.text("entity")?).is_some(),"unknown instance"),
        "prefab.define"|"prefab.remove"|"prefab.instantiate"|"prefab.pool"=>return prefab(p,op),
        "scatter"=>return generate(p,op),
        _ if key.starts_with("navigation.")=>return crate::navigation::edit(p,key,op),
        _ if key.starts_with("audio.")=>return crate::audio::edit(p,key,op),
        _ if key.starts_with("animation.")=>return crate::animation::edit(p,key,op),
        _ if key.starts_with("npc.")=>return crate::npc::edit(p,key,op),
        _ if key.starts_with("water.")=>{
            let mut result=crate::water::edit(p,key,op)?;
            if let Some(previous)=terrain_before{result["geometry"]=crate::geometry::terrain_after(p,key,op,previous)?}
            return Ok(result)
        }
        _ if key.starts_with("level.")=>return crate::levels::edit(p,key,op),
        _ if key.starts_with("plugin.")=>return crate::plugins::edit(p,key,op),
        _ if key.starts_with("geometry.")=>return crate::geometry::edit(p,key,op),
        "asset.remove"=>ensure!(p.assets.remove(op.text("id")?).is_some(),"unknown asset"),
        _=>bail!("unknown operation {key}")
    }
    if let Some(previous)=terrain_before{return crate::geometry::terrain_after(p,key,op,previous)}
    Ok(json!({"op":key}))
}
pub fn patch(p:&mut Project,op:&str,args:&Value)->Result<Value>{
    if op.starts_with("terrain.")||op.starts_with("navigation.")||op.starts_with("water.")||op.starts_with("audio.")||op.starts_with("animation.")||op.starts_with("npc.")||op.starts_with("geometry.")||op.starts_with("plugin.")||op.starts_with("level.")||op=="prefab.instantiate"||op=="prefab.define"||op=="scene.generate"{
        let mut v=args.clone();v["op"]=if op=="scene.generate"{json!("scatter")}else{json!(op)};
        return apply(p,&v)
    }
    let ops=args.get("ops").and_then(Value::as_array).context("expected ops array")?;
    ensure!(!ops.is_empty()&&ops.len()<=4096,"provide 1..4096 operations");
    let mut reports=vec![];
    for (i,item) in ops.iter().enumerate(){
        match apply(p,item){
            Ok(data)=>if reports.len()<16{reports.push(data)},
            Err(e)=>return fault("invalid_patch","Failed to apply an operation to the overlay",json!({"index":i,"op":item["op"],"entity":item["entity"],"detail":format!("{e:#}")}))
        }
    }
    Ok(json!({"applied":ops.len(),"results":reports,"truncated":ops.len()>16}))
}
pub fn query(p:&Project,revision:&str,a:&Value)->Result<Value>{
    let mut rows=vec![];
    let fields:Vec<String>=a.get("fields").map(|v|serde_json::from_value(v.clone())).transpose()?.unwrap_or_default();
    ensure!(fields.len()<=32,"choose up to 32 fields");
    for e in &p.scene.entities{
        if a.opt("id").is_some_and(|id|e.id!=id)||a.opt("tag").is_some_and(|k|!e.tags.iter().any(|s|s==k)){continue}
        if a.opt("owner").is_some_and(|k|e.components.formation.as_ref().is_none_or(|f|f.owner!=k)){continue}
        if a.opt("search").is_some_and(|k|!format!("{} {}",e.name,e.id).to_lowercase().contains(&k.to_lowercase())){continue}
        let mut row=json!(e);
        if let Some(k)=a.opt("component"){
            if row["components"].get(k).is_none()&&row["components"]["Custom"].get(k).is_none(){continue}
        }
        if a.flag("world"){row["world"]=json!(art::scene::entity_matrix(p,e).to_cols_array());}
        if let Some(binding)=p.scene.instances.get(&e.id){row["prefab"]=json!(binding.prefab);}
        if let Some(filters)=a["where"].as_object(){
            if !filters.iter().all(|(path,value)|row.pointer(path)==Some(value)){continue}
        }
        if !fields.is_empty(){
            let mut brief=json!({"id":e.id});
            for key in &fields{
                brief[key]=if key.starts_with('/'){row.pointer(key).cloned().unwrap_or_default()}else{row[key].clone()};
            }
            row=brief
        }
        rows.push(row)
    }
    rows.sort_by(|l,r|l["id"].as_str().cmp(&r["id"].as_str()));
    let filter=crate::error::page_query(a,&["limit","requestKey"]);
    let bind=format!("{}-{}",revision,&world::fingerprint(&filter)[..12]);
    let mut response=page(rows,&bind,a)?;response["revision"]=json!(revision);Ok(response)
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn refreshed_prefab_keeps_explicit_overrides()->Result<()>{
        let mut p=world::fixtures::example();
        patch(&mut p,"scene.patch",&json!({"ops":[
            {"op":"prefab.define","prefab":"beacon","components":{"Light":{"lumens":100,"radius":3,"color":"#ffffff"}}},
            {"op":"prefab.instantiate","prefab":"beacon","id":"beacon_a","at":[1,0,3]},
            {"op":"set","component":"Light","entity":"beacon_a","field":"lumens","value":200},
            {"op":"prefab.define","prefab":"beacon","components":{"Light":{"lumens":300,"radius":4,"color":"#ffaa77"}}}
        ]}))?;
        let c=&entity(&mut p,"beacon_a")?.components;
        assert_eq!(c.transform.translation,[1.,0.,3.]);let l=c.light.as_ref().unwrap();
        assert_eq!(l.color,"#ffaa77");assert_eq!(l.radius,4.);assert_eq!(l.lumens,200.);
        Ok(())
    }
    #[test]fn regenerate_handles_overrides_and_tombstones()->Result<()>{
        let mut p=world::fixtures::example();
        generate(&mut p,&json!({"recipe":"grove","count":6,"seed":302,"bounds":[12,-16,14,-14]}))?;
        let before=p.clone();
        generate(&mut p,&json!({"recipe":"grove"}))?;
        assert_eq!(before.scene.entities,p.scene.entities);
        for i in [1,5]{entity(&mut p,&format!("grove--{i}"))?.components.transform.translation=[5.,3.,7.];}
        apply(&mut p,&json!({"op":"remove","entity":"grove--2"}))?;
        let report=generate(&mut p,&json!({"recipe":"grove","seed":15,"count":4,"tint":"#241820"}))?;
        assert!(p.by_id("grove--2").is_none());
        assert_eq!(report["orphans"],json!(["grove--5"]));
        let e=entity(&mut p,"grove--1")?;
        assert_eq!(e.components.transform.translation,[5.,3.,7.]);assert_eq!(e.components.prop.as_ref().unwrap().tint,"#241820");
        assert!(p.by_id("grove--4").is_none());
        Ok(())
    }
    #[test]fn queries_pin_filters_and_revision()->Result<()>{
        let p=world::fixtures::example();
        let mut a=json!({"owner":"oak","limit":2,"fields":["name","/components/battle.Formation/count"]});
        let one=query(&p,"r_1",&a)?;assert_eq!(one["total"],6);
        a["cursor"]=one["cursor"].clone();let two=query(&p,"r_1",&a)?;
        assert_ne!(one["rows"],two["rows"]);
        assert!(query(&p,"r_2",&a).is_err());a["owner"]=json!("sun");assert!(query(&p,"r_1",&a).is_err());Ok(())
    }
}
