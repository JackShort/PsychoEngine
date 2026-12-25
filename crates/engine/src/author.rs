//! Source operations never modify a live simulation. Each batch is validated as a unit.
use crate::error::{id,fault,Args,page};
use anyhow::{Result,ensure,bail,Context};
use serde::{Serialize,de::DeserializeOwned};
use serde_json::{json,Value};
use std::collections::{BTreeMap,BTreeSet};
use world::{Project,Entity,Components,Instance,Transform,PrefabTree,PrefabNode,PrefabNodeOriginal,apply_component_override};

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
    let max_entities = p.budgets().world.entities;
    ensure!(p.scene.entities.len()<max_entities,"entity budget exceeded (limit {max_entities})");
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
fn compact_override(base:&Value,current:&Value)->Option<Value>{
    if base==current{return None}
    if let (Some(b),Some(c))=(base.as_object(),current.as_object()){
        let mut out=serde_json::Map::new();
        for (k,v) in c{
            match b.get(k){
                Some(bv) if bv==v=>{}
                Some(bv)=>{
                    if let Some(sub)=compact_override(bv,v){out.insert(k.clone(),sub);}
                }
                None=>{out.insert(k.clone(),v.clone());}
            }
        }
        for k in b.keys(){
            if !c.contains_key(k){out.insert(k.clone(),Value::Null);}
        }
        if out.is_empty(){None}else{Some(Value::Object(out))}
    }else{
        Some(current.clone())
    }
}
fn apply_node_override_patch(entity:&mut Entity,patch:&Value)->Result<()>{
    let obj=patch.as_object().context("node override must be an object")?;
    let mut comp_patch=serde_json::Map::new();
    for (k,v) in obj{
        match k.as_str(){
            "name"=>{entity.name=v.as_str().context("override name must be a string")?.into();}
            "tags"=>{entity.tags=serde_json::from_value(v.clone())?;}
            "components"=>{
                let inner=v.as_object().context("override components must be an object")?;
                for (ck,cv) in inner{comp_patch.insert(ck.clone(),cv.clone());}
            }
            _=>{comp_patch.insert(k.clone(),v.clone());}
        }
    }
    if !comp_patch.is_empty(){
        apply_component_override(&mut entity.components,&Value::Object(comp_patch)).map_err(anyhow::Error::msg)?;
    }
    Ok(())
}
fn node_entity_id(root_id:&str,path:&str)->Result<String>{
    if path.is_empty(){return Ok(root_id.to_string())}
    let candidate=format!("{root_id}--{}",path.replace('/',"--"));
    let out=if candidate.len()<=96&&world::valid_id(&candidate){
        candidate
    }else{
        let keep=root_id.len().min(72);
        format!("{}--n_{}",&root_id[..keep],&world::fingerprint(&(root_id,path))[..18])
    };
    id(&out)?;
    Ok(out)
}
fn capture_tree(p:&Project,entity_id:&str,depth:usize)->Result<PrefabNode>{
    ensure!(depth<=world::MAX_PREFAB_DEPTH,"prefab capture depth exceeds {}",world::MAX_PREFAB_DEPTH);
    let e=p.by_id(entity_id).with_context(||format!("unknown entity {entity_id}"))?;
    let mut children=BTreeMap::new();
    for child in p.scene.entities.iter().filter(|c|c.parent.as_deref()==Some(entity_id)){
        let mut child_key=if world::valid_id(&child.name){child.name.clone()}else{child.id.clone()};
        if children.contains_key(&child_key){child_key=child.id.clone();}
        children.insert(child_key,capture_tree(p,&child.id,depth+1)?);
    }
    Ok(PrefabNode{
        name:Some(e.name.clone()),
        prefab:None,
        at:None,
        rotation:None,
        scale:None,
        tags:e.tags.clone(),
        components:Some(Box::new(e.components.clone())),
        overrides:BTreeMap::new(),
        children,
    })
}
fn sync_instance_override(p:&mut Project,target_id:&str){
    let Some(e_comps)=p.by_id(target_id).map(|e|json!(e.components)) else {return};
    for (root_id,binding) in &mut p.scene.instances{
        if binding.originals.is_empty(){continue}
        let path=if root_id==target_id{
            Some(String::new())
        }else{
            binding.nodes.iter().find_map(|(path,id)|(id==target_id).then(||path.clone()))
        };
        if let Some(path)=path{
            if let Some(orig)=binding.originals.get(&path){
                match compact_override(&json!(orig.components),&e_comps){
                    Some(diff)=>{binding.overrides.insert(path,diff);}
                    None=>{binding.overrides.remove(&path);}
                }
            }
            break;
        }
    }
}
pub(crate) fn refresh_prefab_instances(p:&mut Project,changed_prefab:&str)->Result<Value>{
    let affected:BTreeSet<String>=p.scene.prefabs.keys()
        .filter(|name|p.scene.prefab_references(name,changed_prefab))
        .cloned().collect();
    let root_ids:Vec<String>=p.scene.instances.iter()
        .filter(|(_,b)|affected.contains(&b.prefab))
        .map(|(id,_)|id.clone())
        .collect();
    let mut updated=vec![];
    let mut added=vec![];
    let mut removed=vec![];
    let mut orphans=vec![];
    for root_id in root_ids{
        let binding=p.scene.instances.get(&root_id).cloned().context("lost prefab binding")?;
        let prefab_name=binding.prefab.clone();
        if !p.scene.is_tree_prefab(&prefab_name)&&binding.nodes.is_empty()&&binding.originals.is_empty(){
            let src=p.scene.prefabs.get(&prefab_name).context("missing prefab")?.clone();
            let instance=p.scene.entities.iter_mut().find(|e|e.id==root_id).context("lost prefab instance")?;
            let merged=refresh(&json!(binding.original),&json!(instance.components),&json!(src));
            instance.components=serde_json::from_value(merged)?;
            if let Some(slot)=p.scene.instances.get_mut(&root_id){slot.original=src;}
            updated.push(root_id);
            continue;
        }
        let expanded=p.scene.expand_prefab(&prefab_name).map_err(anyhow::Error::msg)?;
        let next_map:BTreeMap<String,world::ExpandedPrefabNode>=expanded.iter().cloned().map(|n|(n.path.clone(),n)).collect();
        let mut next_binding=binding.clone();
        if next_binding.nodes.is_empty(){next_binding.nodes.insert(String::new(),root_id.clone());}
        if next_binding.originals.is_empty(){
            let root_name=p.by_id(&root_id).map_or_else(||root_id.clone(),|e|e.name.clone());
            next_binding.originals.insert(String::new(),PrefabNodeOriginal{
                name:root_name,parent:None,tags:vec![],components:binding.original.clone(),
            });
        }
        // 1. Update existing nodes & create newly added child nodes in topological order.
        for next_node in &expanded{
            let path=&next_node.path;
            let new_orig=PrefabNodeOriginal{
                name:next_node.name.clone(),
                parent:next_node.parent.clone(),
                tags:next_node.tags.clone(),
                components:next_node.components.clone(),
            };
            if let Some(old_orig)=binding.originals.get(path){
                if let Some(ent_id)=next_binding.nodes.get(path).cloned(){
                    if let Some(ent)=p.scene.entities.iter_mut().find(|e|e.id==ent_id){
                        let mut target_next=json!(next_node.components);
                        // Preserve pooled slot marker on root if it was pooled.
                        if path.is_empty() && old_orig.components.driver.as_ref().and_then(|d|d.pool.as_ref()).is_some() {
                            if let Some(pool)=old_orig.components.driver.as_ref().and_then(|d|d.pool.clone()){
                                let mut comps=next_node.components.clone();
                                comps.driver.get_or_insert_default().pool=Some(pool);
                                target_next=json!(comps);
                            }
                        }
                        let merged=refresh(&json!(old_orig.components),&json!(ent.components),&target_next);
                        ent.components=serde_json::from_value(merged)?;
                        if ent.tags==old_orig.tags{ent.tags=next_node.tags.clone();}
                        if ent.name==old_orig.name{ent.name=next_node.name.clone();}
                        match compact_override(&target_next,&json!(ent.components)){
                            Some(diff)=>{next_binding.overrides.insert(path.clone(),diff);}
                            None=>{next_binding.overrides.remove(path);}
                        }
                        let mut saved_orig=new_orig;
                        if path.is_empty() && old_orig.components.driver.as_ref().and_then(|d|d.pool.as_ref()).is_some() {
                            saved_orig.components.driver.get_or_insert_default().pool=old_orig.components.driver.as_ref().and_then(|d|d.pool.clone());
                        }
                        next_binding.originals.insert(path.clone(),saved_orig);
                    }else{
                        next_binding.removed.insert(path.clone());
                        next_binding.nodes.remove(path);
                        next_binding.originals.remove(path);
                        next_binding.overrides.remove(path);
                    }
                }
            }else if !next_binding.removed.contains(path){
                let parent_ent=match &next_node.parent{
                    None=>None,
                    Some(pp)=>{
                        let Some(pid)=next_binding.nodes.get(pp).cloned() else{continue};
                        if p.by_id(&pid).is_none(){continue}
                        Some(pid)
                    }
                };
                let ent_id=node_entity_id(&root_id,path)?;
                let mut new_ent=Entity{
                    id:ent_id.clone(),
                    name:next_node.name.clone(),
                    parent:parent_ent,
                    tags:next_node.tags.clone(),
                    components:next_node.components.clone(),
                };
                if let Some(ov)=next_binding.overrides.get(path).cloned(){
                    apply_node_override_patch(&mut new_ent,&ov)?;
                }
                add(p,new_ent)?;
                next_binding.nodes.insert(path.clone(),ent_id.clone());
                next_binding.originals.insert(path.clone(),new_orig);
                added.push(ent_id);
            }
        }
        // 2. Clean up child nodes removed from the source prefab (deepest first).
        let mut stale:Vec<String>=binding.originals.keys()
            .filter(|path|!path.is_empty()&&!next_map.contains_key(*path))
            .cloned().collect();
        stale.sort_by(|a,b|b.matches('/').count().cmp(&a.matches('/').count()).then(b.cmp(a)));
        for path in stale{
            let old_orig=binding.originals.get(&path).unwrap();
            next_binding.originals.remove(&path);
            next_binding.removed.remove(&path);
            let Some(ent_id)=next_binding.nodes.remove(&path) else {
                next_binding.overrides.remove(&path);
                continue;
            };
            if let Some(ent)=p.by_id(&ent_id).cloned(){
                let has_children=p.scene.entities.iter().any(|e|e.parent.as_deref()==Some(ent_id.as_str()));
                let unmodified=ent.components==old_orig.components&&ent.tags==old_orig.tags;
                if unmodified&&!has_children{
                    p.scene.entities.retain(|e|e.id!=ent_id);
                    next_binding.overrides.remove(&path);
                    removed.push(ent_id);
                }else{
                    // Hand-edited node or node with surviving children: detach cleanly and ensure valid parent.
                    if ent.parent.as_ref().is_some_and(|pid|p.by_id(pid).is_none()){
                        if let Some(e)=p.scene.entities.iter_mut().find(|e|e.id==ent_id){
                            e.parent=Some(root_id.clone());
                        }
                    }
                    next_binding.overrides.remove(&path);
                    orphans.push(ent_id);
                }
            }
        }
        if let Some(root_node)=next_map.get(""){
            let mut orig_root=root_node.components.clone();
            if let Some(pool)=binding.original.driver.as_ref().and_then(|d|d.pool.clone()){
                orig_root.driver.get_or_insert_default().pool=Some(pool);
            }
            next_binding.original=orig_root;
        }
        p.scene.instances.insert(root_id.clone(),next_binding);
        updated.push(root_id);
    }
    let mut out=json!({"prefab":changed_prefab,"updated":updated});
    if !added.is_empty(){out["added"]=json!(added);}
    if !removed.is_empty(){out["removed"]=json!(removed);}
    if !orphans.is_empty(){out["orphans"]=json!(orphans);}
    Ok(out)
}
pub fn define_prefab_tree(p:&mut Project,key:&str,tree:PrefabTree)->Result<Value>{
    let key=id(key)?;
    let prev_flat=p.scene.prefabs.get(key).cloned();
    let prev_tree=p.scene.prefab_trees.get(key).cloned();
    p.scene.prefabs.insert(key.into(),tree.local_root_components());
    p.scene.prefab_trees.insert(key.into(),tree);
    let check=(||->Result<()>{
        let root_expanded=p.scene.expand_prefab(key).map_err(anyhow::Error::msg)?;
        if let Some(root)=root_expanded.first(){
            p.scene.prefabs.insert(key.into(),root.components.clone());
        }
        let all_keys:Vec<String>=p.scene.prefab_trees.keys().cloned().collect();
        for k in all_keys{
            p.scene.expand_prefab(&k).map_err(anyhow::Error::msg)?;
        }
        Ok(())
    })();
    if let Err(err)=check{
        match prev_flat{Some(v)=>{p.scene.prefabs.insert(key.into(),v);}None=>{p.scene.prefabs.remove(key);}}
        match prev_tree{Some(v)=>{p.scene.prefab_trees.insert(key.into(),v);}None=>{p.scene.prefab_trees.remove(key);}}
        return Err(err);
    }
    refresh_prefab_instances(p,key)
}
pub fn instantiate_prefab(p:&mut Project,key:&str,op:&Value)->Result<Value>{
    let key=id(key)?;
    ensure!(p.scene.prefabs.contains_key(key),"unknown prefab");
    let has_overrides=op.get("overrides").is_some_and(|v|!v.is_null());
    if !p.scene.is_tree_prefab(key)&&!has_overrides{
        let original=p.scene.prefabs.get(key).context("unknown prefab")?.clone();
        let mut new=make_entity(op,original.clone())?;
        if let Some(v)=op.get("rotation"){new.components.transform.rotation=serde_json::from_value(v.clone())?;}
        if let Some(v)=op.get("scale"){new.components.transform.scale=serde_json::from_value(v.clone())?;}
        let stable=new.id.clone();
        add(p,new)?;
        p.scene.instances.insert(stable.clone(),Instance{
            prefab:key.into(),original,nodes:BTreeMap::new(),originals:BTreeMap::new(),overrides:BTreeMap::new(),removed:BTreeSet::new(),
        });
        return Ok(json!({"prefab":key,"entity":stable}));
    }
    let root_id=id(op.text("id")?)?.to_string();
    let expanded=p.scene.expand_prefab(key).map_err(anyhow::Error::msg)?;
    let override_map:BTreeMap<String,Value>=if let Some(v)=op.get("overrides").filter(|v|!v.is_null()){
        serde_json::from_value(v.clone()).context("overrides must be a map of nodePath -> patch")?
    }else{BTreeMap::new()};
    let valid_paths:BTreeSet<&str>=expanded.iter().map(|n|n.path.as_str()).collect();
    let mut normalized_overrides:BTreeMap<String,Value>=BTreeMap::new();
    for (ov_key,ov_val) in override_map{
        let target_path=if ov_key.is_empty()||(ov_key=="root"&&!valid_paths.contains("root")){
            String::new()
        }else{ov_key};
        ensure!(valid_paths.contains(target_path.as_str()),"unknown prefab node {target_path} in {key}");
        normalized_overrides.insert(target_path,ov_val);
    }
    let mut node_ids:BTreeMap<String,String>=BTreeMap::new();
    let mut originals:BTreeMap<String,PrefabNodeOriginal>=BTreeMap::new();
    let mut stored_overrides:BTreeMap<String,Value>=BTreeMap::new();
    let mut created_ids:Vec<String>=Vec::with_capacity(expanded.len());
    let mut root_original=Components::default();
    for node in &expanded{
        let ent_id=node_entity_id(&root_id,&node.path)?;
        let parent_id=if node.path.is_empty(){
            op.opt("parent").map(String::from)
        }else{
            let pp=node.parent.as_deref().unwrap_or("");
            Some(node_ids.get(pp).context("missing parent node in prefab expansion")?.clone())
        };
        let orig=PrefabNodeOriginal{
            name:node.name.clone(),
            parent:node.parent.clone(),
            tags:node.tags.clone(),
            components:node.components.clone(),
        };
        let mut ent=Entity{
            id:ent_id.clone(),
            name:if node.path.is_empty(){op.opt("name").unwrap_or(&node.name).into()}else{node.name.clone()},
            parent:parent_id,
            tags:node.tags.clone(),
            components:node.components.clone(),
        };
        if node.path.is_empty(){
            root_original=node.components.clone();
            if let Some(v)=op.get("components"){modify(&mut ent.components,|target|{overlay(target,v);Ok(())})?}
            if let Some(v)=op.get("at"){ent.components.transform.translation=serde_json::from_value(v.clone())?;}
            if let Some(v)=op.get("rotation"){ent.components.transform.rotation=serde_json::from_value(v.clone())?;}
            if let Some(v)=op.get("scale"){ent.components.transform.scale=serde_json::from_value(v.clone())?;}
            if let Some(v)=op.get("tags"){
                let extra:Vec<String>=serde_json::from_value(v.clone())?;
                for t in extra{if !ent.tags.contains(&t){ent.tags.push(t);}}
            }
        }
        if let Some(ov)=normalized_overrides.get(&node.path){
            apply_node_override_patch(&mut ent,ov)?;
        }
        if let Some(diff)=compact_override(&json!(orig.components),&json!(ent.components)){
            stored_overrides.insert(node.path.clone(),diff);
        }
        add(p,ent)?;
        node_ids.insert(node.path.clone(),ent_id.clone());
        originals.insert(node.path.clone(),orig);
        created_ids.push(ent_id);
    }
    p.scene.instances.insert(root_id.clone(),Instance{
        prefab:key.into(),
        original:root_original,
        nodes:node_ids.clone(),
        originals,
        overrides:stored_overrides,
        removed:BTreeSet::new(),
    });
    Ok(json!({"prefab":key,"entity":root_id,"entities":created_ids,"nodes":node_ids}))
}
fn prefab(p:&mut Project,op:&Value)->Result<Value>{
    let key=id(op.text("prefab")?)?;
    match op.text("op")?{
        "prefab.define"=>{
            if let Some(tree_val)=op.get("tree").filter(|v|!v.is_null()){
                ensure!(op.get("components").is_none()&&op.opt("entity").is_none(),"provide one of tree, components or entity");
                let tree:PrefabTree=serde_json::from_value(tree_val.clone()).context("invalid prefab tree")?;
                return define_prefab_tree(p,key,tree);
            }
            if let Some(from)=op.opt("entity"){
                if op.flag("recursive"){
                    let tree=capture_tree(p,from,0)?;
                    return define_prefab_tree(p,key,tree);
                }
            }
            let src:Components=if let Some(from)=op.opt("entity"){entity(p,from)?.components.clone()}else{serde_json::from_value(op["components"].clone())?};
            p.scene.prefabs.insert(key.into(),src);
            p.scene.prefab_trees.remove(key);
            refresh_prefab_instances(p,key)
        }
        "prefab.pool"=>{
            let count=op.int("count",1)?;
            let max_entities=p.budgets().world.entities;
            ensure!(count>=1&&(count as usize)<=max_entities,"prefab pool capacity must be 1..={max_entities}");
            ensure!(p.scene.prefabs.contains_key(key),"unknown prefab");
            ensure!(op.opt("parent").is_none(),"pooled actors must be roots");
            let prefix=op.opt("prefix").unwrap_or(key);
            let is_tree=p.scene.is_tree_prefab(key);
            let mut ids=vec![];
            let mut nodes_per_slot=1usize;
            for i in 0..count{
                let slot_id=format!("{prefix}--{i:03}");
                let mut req=op.clone();
                req["id"]=json!(slot_id);
                if is_tree{
                    let info=instantiate_prefab(p,key,&req)?;
                    nodes_per_slot=info["entities"].as_array().map_or(1,Vec::len);
                    let root=entity(p,&slot_id)?;
                    root.components.driver.get_or_insert_default().pool=Some(key.into());
                    if let Some(inst)=p.scene.instances.get_mut(&slot_id){
                        inst.original.driver.get_or_insert_default().pool=Some(key.into());
                        if let Some(orig)=inst.originals.get_mut(""){
                            orig.components.driver.get_or_insert_default().pool=Some(key.into());
                        }
                    }
                    sync_instance_override(p,&slot_id);
                }else{
                    let original=p.scene.prefabs.get(key).context("unknown prefab")?.clone();
                    let mut e=make_entity(&req,original.clone())?;
                    ensure!(e.parent.is_none(),"pooled actors must be roots");
                    e.components.driver.get_or_insert_default().pool=Some(key.into());
                    add(p,e)?;
                    p.scene.instances.insert(slot_id.clone(),Instance{
                        prefab:key.into(),original,nodes:BTreeMap::new(),originals:BTreeMap::new(),overrides:BTreeMap::new(),removed:BTreeSet::new(),
                    });
                }
                ids.push(slot_id);
            }
            if is_tree{
                Ok(json!({"prefab":key,"slots":ids,"nodesPerSlot":nodes_per_slot}))
            }else{
                Ok(json!({"prefab":key,"slots":ids}))
            }
        }
        "prefab.instantiate"=>instantiate_prefab(p,key,op),
        "prefab.remove"=>{
            ensure!(p.scene.prefabs.remove(key).is_some(),"unknown prefab");
            p.scene.prefab_trees.remove(key);
            Ok(json!({"removed":key}))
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
    let [x0,z0,x1,z1]:[f32;4]=serde_json::from_value(spec["bounds"].clone()).context("bounds are [minX,minZ,maxX,maxZ]")?;
    ensure!(x1>x0&&z1>z0,"invalid bounds");
    let range:[f32;2]=if spec.get("scale").is_some(){serde_json::from_value(spec["scale"].clone())?}else{[0.8,1.25]};
    ensure!(range[0]>0.&&range[0]<=range[1],"invalid scale bounds");
    let mut template=Components::default();
    if let Some(name)=spec.opt("prefab"){
        template=p.scene.prefabs.get(name).context("unknown prefab")?.clone();
    }else{
        template.prop=Some(world::Prop{kind:spec.opt("kind").unwrap_or("tree").into(),tint:spec.opt("tint").unwrap_or("#ffffff").into(),..Default::default()});
    }
    let mut prior:BTreeMap<String,Value>=serde_json::from_value(old.get("originals").cloned().unwrap_or_else(||json!({})))?;
    let mut next=BTreeMap::new();let mut pending=BTreeSet::new();let mut suppressed=vec![];let mut updated=0;
    let mut tags:Vec<String>=spec.get("tags").map(|v|serde_json::from_value(v.clone())).transpose()?.unwrap_or_default();
    tags.push(layer.into());
    let water_field=spec.flag("clearRoads").then(||world::plugin::services::static_water_field(p,None));
    for i in 0..count{
        let stable=format!("{layer}--{i}");
        let key=world::mix(seed.wrapping_add(i.wrapping_mul(73856093)));
        let u=|k:u32|(world::mix(key^k)>>8)as f32/16_777_216.;
        let mut v=template.clone();
        let x=x0+u(1)*(x1-x0);let z=z0+u(2)*(z1-z0);
        let t=p.game.terrain();
        if spec.flag("clearRoads")&&(t.road(x,z)<1.16||water_field.as_ref().is_some_and(|w|w.bank(x,z)<0.1)){continue}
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
/// Controls are plain data, so a wrong word would go unnoticed until a key
/// does nothing.
/// Check the controls when an edit changed them. `before` is what they were.
pub fn check_controls(p:&Project,before:&Value)->Result<()>{
    let now=interface::controls::source(p);
    if now!=before&&let Err(e)=interface::controls::check(now){
        return fault("invalid_controls",&e,json!({"fix":"See schema.describe play.controls"}))
    }
    Ok(())
}
fn apply(p:&mut Project,op:&Value)->Result<Value>{
    let checked=crate::ops::check(op)?;
    let op=checked.as_ref();
    let key=op.text("op")?;
    let terrain_before=crate::plugin::global_author_registry().before_terrain_edit(p,key,op);
    match key{
        "create"=>add(p,make_entity(op,Components::default())?)?,
        "remove"=>{
            let k=op.text("entity")?;
            ensure!(p.by_id(k).is_some(),"unknown entity {k}");
            let mut remove=BTreeSet::from([k.to_string()]);
            if op.flag("recursive"){
                for _ in 0..p.scene.entities.len(){
                    let n=remove.len();
                    for e in &p.scene.entities{if e.parent.as_ref().is_some_and(|s|remove.contains(s)){remove.insert(e.id.clone());}}
                    if n==remove.len(){break}
                }
            }
            p.scene.entities.retain(|e|!remove.contains(&e.id));
            p.scene.instances.retain(|k,_|!remove.contains(k));
            for binding in p.scene.instances.values_mut(){
                let dropped:Vec<String>=binding.nodes.iter()
                    .filter(|(_,eid)|remove.contains(*eid))
                    .map(|(path,_)|path.clone()).collect();
                for path in dropped{
                    binding.nodes.remove(&path);
                    binding.overrides.remove(&path);
                    binding.removed.insert(path);
                }
            }
            return Ok(json!({"removed":remove}))
        }
        "duplicate"=>{
            let k=op.text("entity")?;let new=id(op.text("id")?)?;
            let mut mapping=BTreeMap::from([(k.to_string(),new.to_string())]);
            if op.flag("recursive"){
                for _ in 0..p.scene.entities.len(){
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
                if let Some(mut old)=p.scene.instances.get(from).cloned(){
                    if !old.nodes.is_empty(){
                        old.nodes=old.nodes.into_iter().filter_map(|(path,eid)|mapping.get(&eid).map(|nid|(path,nid.clone()))).collect();
                    }
                    p.scene.instances.insert(to.clone(),old);
                    sync_instance_override(p,to);
                }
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
            let target_id=op.text("entity")?.to_string();
            let host=entity(p,&target_id)?;
            let name=op.text("component")?;
            let custom=name.contains('.');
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
            sync_instance_override(p,&target_id);
        },
        "terrain.configure"=>{
            let value=op.get("value").context("terrain.configure needs value, for example {\"form\":\"flat\"}")?;
            let mut t:world::Terrain=serde_json::from_value(value.clone())?;
            if t.legacy()&&value.get("water").is_none(){t.water=world::Water::River}
            t.validate().map_err(anyhow::Error::msg)?;
            p.game.terrain=Some(t);
        }
        "game.set"=>{
            ensure!(!matches!(op.text("field")?,"id"|"schema"),"project identity and schema need explicit migration");
            let mut next=serde_json::to_value(&p.game)?;
            assign(&mut next,op)?;
            let before=interface::controls::source(p).clone();
            p.game=serde_json::from_value(next)?;
            check_controls(p,&before)?;
        },
        "script.set"=>{
            let source=op.text("source")?;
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
        "audio.set"|"audio.remove"=>return crate::audio::edit(p,key,op),
        "animation.set"|"animation.remove"=>return crate::animation::edit(p,key,op),
        _ if key.starts_with("level.")=>return crate::levels::edit(p,key,op),
        "material.set"|"material.instance"|"material.function"|"material.remove"=>return crate::materials::edit(p,key,op),
        "asset.remove"=>ensure!(p.assets.remove(op.text("id")?).is_some(),"unknown asset"),
        _=>{
            if let Some(res)=crate::plugin::global_author_registry().apply_patch_op_value(key,op,p){
                return res;
            }else{
                let note=crate::plugin::global_author_registry().left_out_note(key).map_or(String::new(),|n|format!(". {n}"));
                bail!("unknown operation {key}{note}")
            }
        }
    }
    if let Some(previous)=terrain_before{
        if let Some(res)=crate::plugin::global_author_registry().after_terrain_edit(p,key,op,previous){
            return res;
        }
    }
    Ok(json!({"op":key}))
}
pub fn patch(p:&mut Project,op:&str,args:&Value)->Result<Value>{
    if op.starts_with("terrain.")||op.starts_with("audio.")||op.starts_with("animation.")||op.starts_with("level.")||matches!(op,"material.set"|"material.instance"|"material.function"|"material.remove")||op=="prefab.instantiate"||op=="prefab.define"||op=="prefab.pool"||op=="scene.generate"||crate::plugin::global_author_registry().command(op).is_some(){
        let mut v=args.clone();v["op"]=if op=="scene.generate"{json!("scatter")}else{json!(op)};
        return apply(p,&v)
    }
    let ops=args.get("ops").and_then(Value::as_array).context("expected ops array")?;
    ensure!(!ops.is_empty()&&ops.len()<=65_536,"provide 1..65536 operations");
    let mut reports=vec![];
    for (i,item) in ops.iter().enumerate(){
        match apply(p,item){
            Ok(data)=>if reports.len()<16{reports.push(data)},
            Err(e)=>return fault("invalid_patch","Failed to apply an operation to the overlay",{
                let known=item["op"].as_str().and_then(crate::ops::get).map(|o|o.describe()).unwrap_or_default();
                json!({"index":i,"op":item["op"],"entity":item.get("entity").or(item.get("id")),"detail":format!("{e:#}"),"fields":known["fields"],"example":known["example"]})
            })
        }
    }
    Ok(json!({"applied":ops.len(),"results":reports,"truncated":ops.len()>16}))
}
pub fn query(p:&Project,revision:&str,a:&Value)->Result<Value>{
    let mut rows=vec![];
    let fields:Vec<String>=a.get("fields").map(|v|serde_json::from_value(v.clone())).transpose()?.unwrap_or_default();
    ensure!(fields.len()<=256,"choose up to 256 fields");
    for e in &p.scene.entities{
        if a.opt("id").is_some_and(|id|e.id!=id)||a.opt("tag").is_some_and(|k|!e.tags.iter().any(|s|s==k)){continue}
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
        let mut p=crate::project::template("blank")?;
        let ops:Vec<Value>=(0..6).map(|i|json!({
            "op":"create","id":format!("unit_{i}"),"name":format!("Unit {i}"),"tags":["unit"],
            "at":[i as f32,0.0,0.0],"components":{"Visual":{"kind":"box"}}
        })).collect();
        patch(&mut p,"scene.patch",&json!({"ops":ops}))?;
        let mut a=json!({"tag":"unit","limit":2,"fields":["name","/components/Visual/kind"]});
        let one=query(&p,"r_1",&a)?;assert_eq!(one["total"],6);
        a["cursor"]=one["cursor"].clone();let two=query(&p,"r_1",&a)?;
        assert_ne!(one["rows"],two["rows"]);
        assert!(query(&p,"r_2",&a).is_err());a["tag"]=json!("other");assert!(query(&p,"r_1",&a).is_err());Ok(())
    }
    #[test]fn nested_prefab_cycle_depth_scale_and_recursive_capture()->Result<()>{
        let mut p=crate::project::template("blank")?;
        // Direct cycle is rejected.
        assert!(apply(&mut p,&json!({
            "op":"prefab.define","prefab":"loop_self",
            "tree":{"children":{"inner":{"prefab":"loop_self"}}}
        })).is_err());
        // Indirect cycle A -> B -> A is rejected.
        apply(&mut p,&json!({"op":"prefab.define","prefab":"node_b","tree":{"children":{"leaf":{"components":{"Visual":{"kind":"box"}}}}}}))?;
        apply(&mut p,&json!({"op":"prefab.define","prefab":"node_a","tree":{"children":{"b":{"prefab":"node_b"}}}}))?;
        let err=apply(&mut p,&json!({"op":"prefab.define","prefab":"node_b","tree":{"children":{"a":{"prefab":"node_a"}}}})).unwrap_err();
        assert!(format!("{err:#}").contains("cycle"),"{err:#}");
        // One level more than allowed is rejected.
        let mut chain=json!({"components":{"Visual":{"kind":"box"}}});
        for i in 0..=world::MAX_PREFAB_DEPTH{chain=json!({"children":{format!("n{i}"):chain}});}
        let depth_err=apply(&mut p,&json!({"op":"prefab.define","prefab":"too_deep","tree":chain})).unwrap_err();
        assert!(format!("{depth_err:#}").contains("depth"),"{depth_err:#}");
        // Non-leaf non-unit scale is rejected.
        let scale_err=apply(&mut p,&json!({
            "op":"prefab.define","prefab":"bad_scale",
            "tree":{"children":{"parent":{"scale":[2,1,1],"children":{"child":{"components":{"Visual":{"kind":"box"}}}}}}}
        })).unwrap_err();
        assert!(format!("{scale_err:#}").contains("scale"),"{scale_err:#}");
        // Recursive capture from an authored scene subtree.
        patch(&mut p,"scene.patch",&json!({"ops":[
            {"op":"create","id":"rig","at":[3,0,4],"tags":["prop"]},
            {"op":"create","id":"rig_head","parent":"rig","at":[0,1.5,0],"components":{"Light":{"color":"#ffeeaa","lumens":80,"radius":5}}},
            {"op":"prefab.define","prefab":"captured_rig","entity":"rig","recursive":true},
            {"op":"prefab.instantiate","prefab":"captured_rig","id":"rig_copy","at":[-2,0,1]}
        ]}))?;
        let tree=p.scene.prefab_trees.get("captured_rig").expect("captured tree");
        assert!(tree.children.contains_key("rig_head"));
        let copy_head=p.by_id("rig_copy--rig_head").expect("instantiated child");
        assert_eq!(copy_head.parent.as_deref(),Some("rig_copy"));
        assert_eq!(copy_head.components.transform.translation,[0.,1.5,0.]);
        assert!(p.validate().is_ok());
        Ok(())
    }
    #[test]fn nested_prefab_instantiate_overrides_and_three_way_refresh()->Result<()>{
        let mut p=crate::project::template("blank")?;
        patch(&mut p,"scene.patch",&json!({"ops":[
            {"op":"prefab.define","prefab":"wallLamp","components":{
                "Visual":{"kind":"sphere","size":[0.2,0.2,0.2],"color":"#dddddd"},
                "Light":{"color":"#ffffff","lumens":100,"radius":4}
            }},
            {"op":"prefab.define","prefab":"slidingDoor","tree":{
                "tags":["door"],
                "children":{
                    "leftPanel":{"at":[-0.5,1,0],"tags":["panel"],
                        "components":{"Visual":{"kind":"box","size":[1,2,0.15],"color":"#445566"}}},
                    "rightPanel":{"at":[0.5,1,0],"tags":["panel"],
                        "components":{"Visual":{"kind":"box","size":[1,2,0.15],"color":"#445566"}}},
                    "lamp":{"prefab":"wallLamp","at":[0,2.3,0.2]},
                    "badge":{"at":[0,1.5,0.1],"components":{"Visual":{"kind":"box","size":[0.2,0.2,0.05],"color":"#aaaaaa"}}},
                    "plaque":{"at":[0,1.1,0.1],"components":{"Visual":{"kind":"box","size":[0.3,0.15,0.05],"color":"#bbbbbb"}}}
                }
            }},
            {"op":"prefab.instantiate","prefab":"slidingDoor","id":"vaultDoor","at":[4,0,-2],
                "rotation":[0,0.70710678,0,0.70710678],
                "overrides":{"lamp":{"Light":{"color":"#ffaa00"}}}},
            // User edits leftPanel color, hand-edits plaque color, and deletes rightPanel.
            {"op":"set","entity":"vaultDoor--leftPanel","component":"Visual","field":"color","value":"#112233"},
            {"op":"set","entity":"vaultDoor--plaque","component":"Visual","field":"color","value":"#998877"},
            {"op":"remove","entity":"vaultDoor--rightPanel"}
        ]}))?;
        let inst=p.scene.instances.get("vaultDoor").expect("instance record");
        assert_eq!(inst.overrides.get("lamp").and_then(|v|v.pointer("/Light/color")),Some(&json!("#ffaa00")));
        assert_eq!(inst.overrides.get("leftPanel").and_then(|v|v.pointer("/Visual/color")),Some(&json!("#112233")));
        assert!(inst.removed.contains(&"rightPanel".to_string()));
        assert_eq!(p.by_id("vaultDoor--lamp").unwrap().parent.as_deref(),Some("vaultDoor"));
        // 1. Live-edit nested sub-prefab `wallLamp`: lumens & radius propagate transitively, override color stays.
        apply(&mut p,&json!({"op":"prefab.define","prefab":"wallLamp","components":{
            "Visual":{"kind":"sphere","size":[0.25,0.25,0.25],"color":"#eeeeee"},
            "Light":{"color":"#00ff00","lumens":250,"radius":8}
        }}))?;
        let lamp=p.by_id("vaultDoor--lamp").unwrap();
        let light=lamp.components.light.as_ref().unwrap();
        assert_eq!(light.color,"#ffaa00");
        assert_eq!(light.lumens,250.);
        assert_eq!(light.radius,8.);
        assert_eq!(lamp.components.visual.as_ref().unwrap().size,[0.25,0.25,0.25]);
        // 2. Live-edit outer prefab: resize leftPanel, add `sensor`, delete `badge` (unmodified) and `plaque` (hand-edited).
        apply(&mut p,&json!({"op":"prefab.define","prefab":"slidingDoor","tree":{
            "tags":["door"],
            "children":{
                "leftPanel":{"at":[-0.5,1,0],"tags":["panel"],
                    "components":{"Visual":{"kind":"box","size":[1.2,2.2,0.15],"color":"#778899"}}},
                "rightPanel":{"at":[0.5,1,0],"tags":["panel"],
                    "components":{"Visual":{"kind":"box","size":[1.2,2.2,0.15],"color":"#778899"}}},
                "lamp":{"prefab":"wallLamp","at":[0,2.4,0.2]},
                "sensor":{"at":[0,1,1.2],"tags":["sensor"],
                    "components":{"Visual":{"kind":"box","size":[1.5,2,1],"color":"#22aa22"}}}
            }
        }}))?;
        // leftPanel gets new size, keeps hand-edited color.
        let left=p.by_id("vaultDoor--leftPanel").unwrap().components.visual.as_ref().unwrap();
        assert_eq!(left.size,[1.2,2.2,0.15]);
        assert_eq!(left.color,"#112233");
        // rightPanel stays deleted (tombstone respected).
        assert!(p.by_id("vaultDoor--rightPanel").is_none());
        // lamp gets new relative translation while keeping color override and transitive lumens.
        let lamp=p.by_id("vaultDoor--lamp").unwrap();
        assert_eq!(lamp.components.transform.translation,[0.,2.4,0.2]);
        assert_eq!(lamp.components.light.as_ref().unwrap().color,"#ffaa00");
        assert_eq!(lamp.components.light.as_ref().unwrap().lumens,250.);
        // New child `sensor` was added and parented.
        let sensor=p.by_id("vaultDoor--sensor").expect("added sensor");
        assert_eq!(sensor.parent.as_deref(),Some("vaultDoor"));
        // Unmodified deleted child `badge` was removed.
        assert!(p.by_id("vaultDoor--badge").is_none());
        // Hand-edited deleted child `plaque` was retained as an orphan.
        let plaque=p.by_id("vaultDoor--plaque").expect("hand-edited orphan retained");
        assert_eq!(plaque.components.visual.as_ref().unwrap().color,"#998877");
        // Scene round-trips through JSON cleanly with flat & tree prefabs coexisting.
        let json_val=serde_json::to_value(&p.scene)?;
        assert!(json_val["prefabs"]["wallLamp"].get("Light").is_some());
        assert!(json_val["prefabs"]["slidingDoor"].get("tree").is_some());
        let roundtrip:world::Scene=serde_json::from_value(json_val)?;
        assert_eq!(roundtrip,p.scene);
        assert!(p.validate().is_ok(), "{:?}", p.issues());
        Ok(())
    }
    #[test]fn prefab_pool_reserves_multi_entity_subtrees()->Result<()>{
        let mut p=crate::project::template("blank")?;
        patch(&mut p,"scene.patch",&json!({"ops":[
            {"op":"prefab.define","prefab":"slidingDoor","tree":{
                "components":{"Driver":{}},
                "children":{
                    "left":{"at":[-0.5,1,0],"components":{"Visual":{"kind":"box","size":[1,2,0.1]}}},
                    "right":{"at":[0.5,1,0],"components":{"Visual":{"kind":"box","size":[1,2,0.1]}}}
                }
            }},
            {"op":"prefab.pool","prefab":"slidingDoor","count":2,"prefix":"doorPool"}
        ]}))?;
        for idx in 0..2{
            let root=format!("doorPool--{idx:03}");
            assert_eq!(p.by_id(&root).unwrap().components.driver.as_ref().unwrap().pool.as_deref(),Some("slidingDoor"));
            assert_eq!(p.by_id(&format!("{root}--left")).unwrap().parent.as_deref(),Some(root.as_str()));
            assert_eq!(p.by_id(&format!("{root}--right")).unwrap().parent.as_deref(),Some(root.as_str()));
        }
        assert!(p.validate().is_ok(), "{:?}", p.issues());
        Ok(())
    }
    #[test]fn deep_hierarchy_duplicate_remove_and_large_prefab_pool_do_not_truncate()->Result<()>{
        let mut p=crate::project::template("blank")?;
        // Build a 40-level deep hierarchy (> old hardcoded 32-level cap).
        let mut ops=Vec::new();
        for i in 0..40{
            let mut op=json!({"op":"create","id":format!("chain_{i}")});
            if i>0{op["parent"]=json!(format!("chain_{}",i-1));}
            ops.push(op);
        }
        patch(&mut p,"scene.patch",&json!({"ops":ops}))?;
        let dup=apply(&mut p,&json!({"op":"duplicate","entity":"chain_0","id":"copy_0","recursive":true}))?;
        assert_eq!(dup["created"].as_object().unwrap().len(),40);
        let rem=apply(&mut p,&json!({"op":"remove","entity":"copy_0","recursive":true}))?;
        assert_eq!(rem["removed"].as_array().unwrap().len(),40);
        // Query with >32 requested fields succeeds cleanly.
        let fields:Vec<String>=(0..40).map(|i|format!("f_{i}")).collect();
        let q=query(&p,"r_1",&json!({"id":"chain_0","fields":fields}))?;
        assert_eq!(q["total"],1);
        // prefab.pool accepts >512 slots under unconstrained defaults, and respects explicit entity budgets.
        patch(&mut p,"scene.patch",&json!({"ops":[
            {"op":"prefab.define","prefab":"spark","components":{"Driver":{}}},
            {"op":"prefab.pool","prefab":"spark","count":600,"prefix":"sp"}
        ]}))?;
        assert!(p.by_id("sp--599").is_some());
        p.game.budgets=Some(world::Budgets{world:Some(world::WorldBudgets{entities:Some(10),..Default::default()}),..Default::default()});
        assert!(apply(&mut p,&json!({"op":"prefab.pool","prefab":"spark","count":11,"prefix":"over"})).is_err());
        Ok(())
    }
}
