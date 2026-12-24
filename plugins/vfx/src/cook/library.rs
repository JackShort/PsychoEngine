//! A linked library retains each editable source but shares one bounded
//! scheduler, set of GPU resources, and set of IDs at run time. All local
//! references are checked in isolation before they acquire a namespace.
use super::*;

pub fn compose(a:&Value,files:&Files)->Check<Value>{
    fields(a, "id members description")?;
    let mut members=vec![];
    for item in arr(a,"members",1,EMITTERS)?{
        fields(item,"id preset effect file digest")?;
        let alias=name(string(item,"id")?)?;
        let mut input=item.clone();
        if let Some(f)=item.get("file"){
            if item.get("effect").is_some(){return Err("use one source per member".into())}
            input["effect"]=assets::read(files,f.as_str().ok_or("expected a file id")?)?;
        }
        if let Some(expected)=item.get("digest"){input["expected"]=expected.clone()}
        let source=assets::document("validate",&input,&Files::new()).map_err(|e|format!("members.{alias}: {e}"))?;
        members.push(json!({"id":alias,"source":source}));
    }
    Ok(json!({"schema":1,"id":name(string(a,"id")?)?,"description":text(a,"description","")?,"members":members}))
}
fn bind(x:&mut Value,k:&str,alias:&str){
    if let Some(v)=x[k].as_str(){x[k]=json!(format!("{alias}.{v}"))}
}
pub fn compile(doc:&Value)->Check<System>{
    fields(doc,"schema id description members parent overrides graphics")?;
    uint(doc,"schema",1,1,1)?;
    let mut ids=BTreeSet::new();
    let mut lock=vec![];
    let mut resources=vec![];
    let mut variants=resolve::Variants::new();
    let mut params=Object::new();
    let mut emitters=vec![];
    let mut modules=vec![];
    let mut partition=vec![];
    let mut owners=BTreeMap::new();
    for item in arr(doc,"members",1,EMITTERS)?{
        fields(item,"id source")?;
        let alias=name(string(item,"id")?)?;
        let id=key(alias);
        if alias.contains('.')||!ids.insert(id){
            return Err(format!("member {alias} needs a unique key without dots"))
        }
        let src=&item["source"];
        // The single-effect grammar excludes nested collections.
        inheritance::validate(src)?;
        let (expanded,local)=resolve::validated(src).map_err(|e|format!("members.{alias}.source.{e}"))?;
        for ((emitter,step),(param,mut rows)) in local.variants{
            for m in &mut rows{bind(m,"param",alias)}
            variants.insert((format!("{alias}.{emitter}"),step),(format!("{alias}.{param}"),rows));
        }
        for mut receipt in local.resources{
            receipt["member"]=json!(alias);
            resources.push(receipt);
        }
        let original=src;
        let src=&expanded;
        let first=emitters.len();
        if let Some(entries)=src["params"].as_object(){
            for (k,entry) in entries {
                let label=format!("{alias}.{k}");
                params.insert(label.clone(),entry.clone());
                owners.insert(label,id);
            }
        }
        for module in arr(src,"modules",0,PROGRAMS)?{
            let mut m=module.clone();
            bind(&mut m,"id",alias);
            if let Some(inputs)=m.get_mut("inputs").and_then(Value::as_object_mut){
                for x in inputs.values_mut(){bind(x,"param",alias)}
            }
            modules.push(m)
        }
        for emitter in arr(src,"emitters",1,EMITTERS)?{
            let mut e=emitter.clone();
            let spec=local.plan.emitters[partition.len()-first];
            partition.push((id,local.plan.seed,key(string(&e,"id")?),spec));
            bind(&mut e,"id",alias);
            if let Some(inputs)=e.pointer_mut("/presentation/inputs").and_then(Value::as_object_mut){
                for value in inputs.values_mut(){bind(value,"param",alias)}
            }
            if let Some(inputs)=e.pointer_mut("/presentation/grid/inputs").and_then(Value::as_object_mut){
                for value in inputs.values_mut(){bind(value,"param",alias)}
            }
            for k in ["duration","period"]{
                if let Some(d)=src.get(k){if e.get(k).is_none(){e[k]=d.clone()}}
            }
            for path in ["/spawn/rate","/init/tint","/init/width","/init/scalePosition","/shape/scale","/shape/radius"]{
                if let Some(node)=e.pointer_mut(path){bind(node,"param",alias)}
            }
            if let Some(rows)=e.get_mut("update").and_then(Value::as_array_mut){
                for m in rows{bind(m,"module",alias);bind(m,"param",alias)}
            }
            if let Some(rows)=e.pointer_mut("/spawn/modules").and_then(Value::as_array_mut){
                for m in rows{bind(m,"module",alias)}
            }
            if let Some(rows)=e.get_mut("events").and_then(Value::as_array_mut){
                for event in rows{bind(event,"emit",alias)}
            }
            emitters.push(e);
        }
        lock.push(json!({"id":alias,"key":id,"source":src["id"],"digest":digest(original),
            "seed":local.plan.seed,"seedPolicy":text(src,"seedPolicy","instance")?,"quality":text(src,"quality","adaptive")?,
            "bounds":src["bounds"],"slots":local.slots,"emitterStart":first,"emitterCount":emitters.len()-first,
            "path":format!("members/{alias}/source"),"dependencies":original["dependencies"]}));
    }
    let flat=json!({"schema":1,"id":doc["id"],"params":params,"modules":modules,"emitters":emitters});
    let mut system=lower::with_variants(&flat,variants)?;
    for (i,(id,seed,salt,spec)) in partition.into_iter().enumerate(){
        system.plan.emitters[i].flags|=spec.flags&(FIXED_SEED|FIXED_QUALITY);
        system.plan.emitters[i].period=spec.period;
        system.info[i]["periodTicks"]=json!(spec.period);
        system.plan.members[i]=id;
        system.plan.member_seeds[i]=seed;
        system.plan.emitter_salts[i]=salt;
        system.info[i]["effect"]=json!(id);
    }
    for (label,i) in &system.params {
        system.plan.param_members[*i as usize]=*owners.get(label).ok_or("missing parameter owner")?;
    }
    if !sim::valid(&system.plan){return Err("invalid cross-member reference".into())}
    for item in &resources{
        if item["fallback"]==true{
            system.warnings.push(json!({"rule":"asset.fallback","member":item["member"],"resource":item}))
        }
    }
    system.resources=resources;
    system.members=lock;
    Ok(system)
}
