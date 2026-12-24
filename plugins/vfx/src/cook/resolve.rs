//! Materialize dependency inputs once, before emitting the portable source.
//! Only named, typed references are expanded. The cooker never evaluates a
//! path or accepts an unpinned external object.
use super::*;

fn kind(data:&Value)->Check<&str>{
    selector(data,"type","curve gradient vectorField distanceField mesh mask spline","")?;
    fields(data,"type data")?;
    obj(&data["data"],"resource.data")?;
    string(data,"type")
}
fn check_decl(d:&Value)->Check<(&str,&str)>{
    fields(d,"id type digest file optional fallback provenance")?;
    let id=name(string(d,"id")?)?;
    selector(d,"type","curve gradient vectorField distanceField mesh mask spline","")?;
    if let Some(path)=d.get("file"){name(path.as_str().ok_or("expected a named input")?)?;}
    if let Some(h)=d.get("digest"){
        if !h.as_str().is_some_and(|s|s.len()==64 && s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))){
            return Err(format!("dependencies.{id}.digest: expected lowercase SHA-256"))
        }
    }else if d.get("file").is_some(){return Err(format!("dependencies.{id}.digest required for imports"))}
    if d.get("provenance").is_some() {text(d,"provenance","")?;}
    let ty=string(d,"type")?;
    if flag(d,"optional")?{
        let fallback=d.get("fallback").ok_or_else(||format!("dependencies.{id}.fallback required"))?;
        if kind(fallback)?!=ty{return Err(format!("dependencies.{id}.fallback: expected {ty}"))}
    }else if d.get("fallback").is_some(){return Err(format!("dependencies.{id}.fallback needs optional:true"))}
    Ok((id,ty))
}
pub fn include(doc:&mut Value,files:&Files)->Check<()>{
    if let Some(items)=doc.get_mut("members").and_then(Value::as_array_mut){
        for m in items {
            if let Some(src)=m.get_mut("source"){
                // Defend the same depth boundary as the library compiler.
                if src.get("members").is_some(){return Err("nested library".into())}
                include(src,files)?
            }
        }
        return Ok(())
    }
    // Existing embedded data takes precedence. Replacing a pinned input
    // requires an explicit source edit, even if an input name is reused.
    let mut imported=Object::new();
    for item in arr(doc,"dependencies",0,CURVES)?{
        let (id,_)=check_decl(item)?;
        if doc["resources"].get(id).is_some(){continue}
        if let Some(file)=item["file"].as_str().filter(|f|files.contains_key(*f)){
            imported.insert(id.into(),assets::read(files,file)?);
        }
    }
    if !imported.is_empty(){
        if doc.get("resources").is_none(){doc["resources"]=json!({})}
        doc["resources"].as_object_mut().ok_or("resources must be a map")?.extend(imported)
    }
    Ok(())
}

struct Table{
    data:BTreeMap<String,Value>,
    paths:BTreeMap<String,Vec<String>>,
    optional:BTreeSet<String>,
}
impl Table{
    fn load(doc:&Value)->Check<Self>{
        let mut data=BTreeMap::new();
        let mut optional=BTreeSet::new();
        if let Some(resources)=doc.get("resources"){
            let resources=obj(resources,"resources")?;
            if resources.len()>CURVES{return Err(format!("resources: limit {CURVES}"))}
            for (id,item) in resources{
                name(id)?;
                kind(item).map_err(|e|format!("resources.{id}.{e}"))?;
                data.insert(id.clone(),item.clone());
            }
        }
        let mut names=BTreeSet::new();
        for d in arr(doc,"dependencies",0,CURVES)?{
            let (id,ty)=check_decl(d)?;
            if !names.insert(id){return Err(format!("dependencies.{id}: duplicate"))}
            if let Some(actual)=data.get(id){
                if kind(actual)?!=ty{return Err(format!("dependencies.{id}: expected {ty}"))}
                let found=digest(actual);
                if d.get("digest").is_some_and(|pin|*pin!=found){
                    return Err(format!("dependencies.{id}.digest: found {found}, expected {}",d["digest"]))
                }
            }else if flag(d,"optional")?{
                optional.insert(id.into());
                data.insert(id.into(),d["fallback"].clone());
            }else{return Err(format!("dependencies.{id}: missing required {ty}"))}
        }
        if data.len()>CURVES{return Err(format!("resources: limit {CURVES} including fallbacks"))}
        Ok(Self{data,optional,paths:BTreeMap::new()})
    }
    fn apply(&mut self,node:&mut Value,path:String,shape:bool)->Check<()>{
        if node.get("asset").is_none(){return Ok(())}
        let id=name(string(node,"asset")?)?.to_owned();
        let item=self.data.get(&id).ok_or_else(||format!("{path}.asset: missing {id}"))?;
        let ty=kind(item)?;
        let expected=if shape{
            let t=text(node,"type",ty)?;
            if !matches!(t,"spline"|"mesh"|"mask"){return Err(format!("{path}.asset: invalid shape {t}"))}
            t
        }else{match string(node,"type")?{
            "colorOverLife"=>"gradient","opacityOverLife"|"sizeOverLife"|"stretchOverLife"|"dragOverLife"|"rotationOverLife"|"temperatureOverLife"=>"curve",
            "collide" if node["surface"]=="sdf"=>"distanceField","vectorField"=>"vectorField",other=>return Err(format!("{path}.asset not supported on {other}"))
        }};
        if ty!=expected{return Err(format!("{path}.asset: {id} has type {ty}, expected {expected}"))}
        let target=node.as_object_mut().ok_or("expected object")?;
        target.remove("asset");
        if shape {target.insert("type".into(),json!(ty));}
        let allowed=match ty {
            "mesh"=>"triangles","spline"=>"points","mask"=>"points weights",
            "vectorField"|"distanceField"=>"origin spacing dimensions values",
            _=>"keys interpolation extrapolate",
        };
        fields(&item["data"],allowed).map_err(|e|format!("resources.{id}.data.{e}"))?;
        for (key,data) in obj(&item["data"],"resource")?{
            if target.insert(key.clone(),data.clone()).is_some(){
                return Err(format!("{path}.{key}: conflicts with resource {id}"))
            }
        }
        self.paths.entry(id).or_default().push(path);
        Ok(())
    }
}
// Keep the author document unchanged. The selector side table belongs only
// to the compiler. Empty step IDs denote a shape rather than an update.
pub type Variants=BTreeMap<(String,String),(String,Vec<Value>)>;
impl Table{
    fn select(&mut self,doc:&Value,variants:&mut Variants,emitter:&str,step:&str,node:&mut Value)->Check<()>{
        let shape=step.is_empty();
        let path=if shape{format!("emitters.{emitter}.shape")}else{format!("emitters.{emitter}.update.{step}")};
        if !node["asset"].is_object(){return self.apply(node,path,shape)}
        let spec=&node["asset"];
        fields(spec,"param")?;
        let param=name(string(spec,"param")?)?.to_string();
        let d=&doc["params"][&param];
        let ty=match d["type"].as_str(){
            Some("asset")=>string(d,"kind")?,
            Some("curve"|"gradient")=>string(d,"type")?,
            _=>return Err(format!("{path}.asset.param: expected a declared curve, gradient or asset, got {param}"))
        };
        let mut items=Vec::new();
        for (n,label) in arr(d,"values",1,32)?.iter().enumerate(){
            let id=name(label.as_str().ok_or("expected a resource ID")?)?;
            let field=format!("params.{param}.values[{n}]");
            let data=self.data.get(id).ok_or_else(||format!("{field}: missing {ty} resource {id} for {path}"))?;
            if kind(data)?!=ty{return Err(format!("{field}: expected {ty} for {path}, got {} resource {id}",kind(data)?))}
            let mut item=node.clone();
            item["asset"]=json!(id);
            self.apply(&mut item,format!("{path}.asset.{param}.{id}"),shape)?;
            items.push(item)
        }
        *node=items[0].clone();
        variants.insert((emitter.to_string(),step.to_string()),(param,items));
        Ok(())
    }
}
fn expand(doc:&Value)->Check<(Value,Vec<Value>,Variants)>{
    let mut t=Table::load(doc)?;
    let mut variants=Variants::new();
    let mut source=doc.clone();
    if let Some(map)=source.as_object_mut(){map.remove("resources");map.remove("dependencies");}
    for e in source.get_mut("emitters").and_then(Value::as_array_mut).into_iter().flatten(){
        let label=string(e,"id")?.to_owned();
        if let Some(x)=e.get_mut("shape"){
            t.select(doc,&mut variants,&label,"",x)?
        }
        for m in e.get_mut("update").and_then(Value::as_array_mut).into_iter().flatten(){
            let id=string(m,"id")?.to_owned();
            t.select(doc,&mut variants,&label,&id,m)?;
        }
    }
    let mut locks=vec![];
    for (id,r) in t.data{
        let paths=t.paths.get(&id).ok_or_else(||format!("resources.{id}: not referenced"))?;
        locks.push(json!({"id":id,"type":r["type"],"digest":digest(&r),"fallback":t.optional.contains(&id),"paths":paths}));
    }
    Ok((source,locks,variants))
}
pub fn needed(doc:&Value)->bool{
    doc.get("resources").is_some()||doc.get("dependencies").is_some()||
        doc["params"].as_object().is_some_and(|m|m.values().any(|d|matches!(d["type"].as_str(),Some("asset"|"curve"|"gradient"))))
}
pub fn validated(doc:&Value)->Check<(Value,System)>{
    if !needed(doc){
        return Ok((doc.clone(),lower::single(doc)?))
    }
    let (flat,locks,variants)=expand(doc)?;
    let mut sys=lower::with_variants(&flat,variants)?;
    if let Some(table)=doc["resources"].as_object(){
        let mut backup=table.clone();
        for dep in arr(doc,"dependencies",0,CURVES)?{
            if flag(dep,"optional")?{backup.remove(string(dep,"id")?);}
        }
        if backup.len()<table.len(){
            let mut fallback=doc.clone();
            fallback["resources"]=Value::Object(backup);
            let (substitute,_,choices)=expand(&fallback)?;
            lower::with_variants(&substitute,choices).map_err(|e|format!("fallback.{e}"))?;
        }
    }
    for lock in &locks{
        if lock["fallback"]==true{
            sys.warnings.push(json!({"rule":"asset.fallback","path":format!("dependencies.{}",string(lock,"id")?),"resource":lock}));
        }
    }
    sys.resources=locks;
    Ok((flat,sys))
}
/// Validate a reusable resource using the same compiler as its consumer.
/// There is deliberately no alternate fast path with looser bounds.
pub fn resource(a:&Value,files:&Files)->Reply{
    fields(a,"resource target")?;
    if files.contains_key("resource")==a.get("resource").is_some(){
        return Err("choose one resource argument or resource input".into())
    }
    let value=if let Some(v)=a.get("resource"){v.clone()}else{assets::read(files,"resource")?};
    let ty=kind(&value)?;
    let mut item=json!({"id":"probe","capacity":1,"spawn":{"rate":1},"init":{"life":1},"render":[{"type":"sprite"}]});
    if ty!="curve"&&a.get("target").is_some(){return Err("target applies to scalar curves".into())}
    let target=match ty{
        "curve"=>text(a,"target","sizeOverLife")?,
        "gradient"=>"colorOverLife",
        "vectorField"=>ty,
        "distanceField"=>"collide",
        _=>"shape",
    };
    if target=="shape"{
        item["shape"]=json!({"asset":"value"});
    }else{
        item["update"]=json!([{"id":"sample","type":target,"asset":"value"}]);
        if ty=="distanceField"{item["update"][0]["surface"]=json!("sdf");}
    }
    let source=json!({"schema":1,"id":"test","resources":{"value":value},"emitters":[item]});
    let s=lower::compile(&source)?;
    let digest=digest(&value);
    let data=json_file("resource",&value);
    let source=json_file("source",&value);
    Ok((json!({"schema":1,"type":ty,"target":target,"digest":digest,"samples":s.curves,
        "dependency":{"id":"value","type":ty,"file":"resource","digest":digest}}),vec![data,source]))
}
