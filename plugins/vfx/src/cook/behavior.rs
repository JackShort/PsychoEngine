use super::*;

pub fn lower(s:&mut System,i:usize,e:&mut Emitter,row:&Value)->Check<Value>{
    let mut writes=json!({"velocity":"init","tint":"init","width":"init","position":"shape","life":"init"});
    let mut seen=BTreeSet::new();
    let mut attrs=BTreeMap::<usize,(String,f32)>::new();
    let mut schema=BTreeMap::<String,(usize,String)>::new();
    let mut next_point=e.point_count as usize;
    if let Some((_,values))=s.variants.get(&(s.names[i].clone(),String::new())){
        next_point*=values.len();
    }
    let mut limit=None;
    let updates=arr(row,"update",0,16)?;
    let births=arr(&row["spawn"],"modules",0,16)?;
    if births.len()+updates.len()>16{
        return Err("spawn.modules and update permit 16 steps combined".into())
    }
    // Store births after updates so named event indices remain stable.
    // Compile them first to report actual writer order and check shared slots.
    let mut streams=BTreeSet::new();
    for (j,m) in births.iter().enumerate(){
        let label=name(string(m,"id")?)?;
        let stream=key(label);
        if !seen.insert(label)||stream==0||!streams.insert(stream){
            return Err(format!("spawn.modules.{label}: duplicate ID or stream collision"))
        }
        fields(m,"id module").map_err(|why|format!("spawn.modules.{label}.{why}"))?;
        let program=string(m,"module")?;
        let mode=*s.programs.get(program).ok_or_else(||format!("spawn.modules.{label}: unknown module {program}"))?;
        let report=&s.modules[mode as usize];
        let op=match report["stage"].as_str(){
            Some("particleSpawn")=>op::BIRTH,
            Some("particleEvent") if row["spawn"]["eventOnly"]==true=>op::RESPONSE,
            Some("particleEvent")=>return Err(format!("spawn.modules.{label}: particleEvent requires spawn.eventOnly:true")),
            _=>return Err(format!("spawn.modules.{label}: declare module {program} with stage particleSpawn or particleEvent"))
        };
        track(report,"spawn.modules",label,e,&mut schema,&mut attrs,&mut writes)?;
        e.modules[updates.len()+j]=Module{op,mode,param:stream,..Default::default()};
        e.module_count+=1;
    }
    for (j,m) in updates.iter().enumerate(){
        let label=name(string(m,"id")?)?;
        if !seen.insert(label){return Err(format!("update.{label}: duplicate module ID"))}
        let first=next_point;
        let node=module(s,i,m,e.shape,&mut next_point).map_err(|why|format!("update.{label}.{why}"))?;
        if let Some((name,variants))=s.variants.get(&(s.names[i].clone(),label.into())).cloned(){
            let slot=s.lookup(&name)?;
            if node.curve!=0{
                s.plan.choices.curves[node.curve as usize-1]=slot;
            }else{
                s.plan.choices.fields[i][first]=slot;
            }
            for (ordinal,item) in variants.iter().enumerate(){
                if ordinal>0{
                    if node.curve==0&&["origin","spacing","dimensions"].iter().any(|k|item[*k]!=m[*k]){
                        return Err(format!("update.{label}.asset.{name}[{ordinal}]: expected matching origin, spacing and dimensions"));
                    }
                    module(s,i,item,e.shape,&mut next_point).map_err(|why|format!("update.{label}.asset.{name}[{ordinal}]: {why}"))?;
                }
                if node.curve!=0{
                    let sample=s.curves.last_mut().unwrap();
                    sample["parameter"]=json!(name);
                    sample["choice"]=s.definitions[&name]["values"][ordinal].clone();
                }
            }
        }
        if node.op==op::COLLIDE{
            let value=node.mode>>LIMIT_SHIFT;
            if limit.replace(value).is_some_and(|prior|prior!=value){
                return Err(format!("update.{label}.maxContacts: specify the same lifetime cap on all collision modules"))
            }
        }
        let output=match node.op{
            op::COLLIDE|op::ORBIT|op::INSTANCE_ORBIT|op::FOLLOW=>"position",op::SIZE=>"width",
            op::OPACITY|op::COLOR|op::TEMPERATURE=>"tint",op::STRETCH=>"stretch",op::ROTATION=>"rotation",
            op::CUSTOM=>{
                let report=&s.modules[node.mode as usize];
                if report["stage"]!="particleUpdate"{
                    return Err(format!("update.{label}: {} belongs in spawn.modules",report["stage"]))
                }
                track(report,"update",label,e,&mut schema,&mut attrs,&mut writes)?;
                ""
            }
            _=>"velocity",
        };
        if !output.is_empty(){writes[output]=json!(label)}
        e.modules[j]=node;e.module_count+=1;
    }
    Ok(writes)
}
fn track(report:&Value,step:&str,label:&str,e:&mut Emitter,
    schema:&mut BTreeMap<String,(usize,String)>,attrs:&mut BTreeMap<usize,(String,f32)>,writes:&mut Value)->Check<()>{
    for (k,d) in report["attributes"].as_object().into_iter().flat_map(|a| a.iter()){
        let slot=d["slot"].as_u64().ok_or("missing typed attribute slot")? as usize;
        let ty=d["type"].as_str().ok_or("missing attribute type")?;
        let lanes=match ty {
            "number"|"boolean"=>1, "vec2"=>2, "vec3"=>3, "vec4"=>4,
            _=>return Err(format!("{step}.{label}: unknown attribute type {ty}")),
        };
        if slot>4-lanes{return Err(format!("{step}.{label}: invalid slot at attributes.{k}"))}
        let signature=(slot,ty.to_string());
        if schema.insert(k.clone(),signature.clone()).is_some_and(|old|old!=signature){
            return Err(format!("{step}.{label}: conflicting type or slot at attributes.{k}"))
        }
        for lane in slot..slot+lanes {
            let value=report["initial"][lane].as_f64().ok_or("missing attribute initializer")? as f32;
            let def=(k.clone(),value);
            if attrs.insert(lane,def.clone()).is_some_and(|old|old!=def){
                return Err(format!("{step}.{label}: conflicting initializer at attributes.{k} lane {lane}"))
            }
            e.attributes[lane]=value;
        }
    }
    for field in report["writes"].as_array().into_iter().flatten().filter_map(Value::as_str){
        writes[field]=json!(label);
        if field=="size"{writes["width"]=json!(label)}
    }
    Ok(())
}
fn vec4(p:Vec3,w:f32)->Vec4{[p[0],p[1],p[2],w]}
fn module(s:&mut System,i:usize,m:&Value,shape:u32,next_point:&mut usize)->Check<Module>{
    let mut n=Module::default();
    let what=string(m,"type")?;
    let allowed=match what{
        "gravity"=>{
            n.op=if selector(m,"frame","world instance","world")?==0{op::GRAVITY}else{op::INSTANCE_GRAVITY};
            n.a=vec4(vector(&m["value"],"value")?,0.);
            "value frame"
        }
        "drag"|"speedLimit"=>{
            n.op=if what=="drag"{op::DRAG}else{op::LIMIT};
            n.a[0]=float(&m["value"],"value",0.,100000.)?;"value"
        }
        "collide"=>{
            n.op=op::COLLIDE;
            n.mode=selector(m,"response","expire bounce slide stick","expire")?
                   | match selector(m,"surface","plane water terrain scene sdf","plane")?{
                       0=>0,1=>16,2=>32,3=>SCENE,_=>SDF
                   };
            n.mode|=uint(m,"maxContacts",0,0,65535)?<<LIMIT_SHIFT;
            if selector(m,"fallback","ignore plane","ignore")?!=0{
                if n.mode & (48|SCENE|SDF)==0{return Err("collision fallback only applies to scene, sdf, terrain or water".into())}
                n.mode|=PLANE_FALLBACK;
            }
            n.a=[num(m,"planeY",0.,-1e5,1e5)?,num(m,"radius",0.,0.,100.)?,
                num(m,"restitution",0.5,0.,1.)?,num(m,"friction",0.2,0.,1.)?];
            collision(s,i,m,&mut n,next_point)?
        }
        "attract"|"repel"|"vortex"|"orbit"=>{
            let framed=selector(m,"frame","world instance","world")?!=0;
            n.op=match (what,framed){
                ("vortex",false)=>op::VORTEX,("vortex",true)=>op::INSTANCE_VORTEX,
                ("orbit",false)=>op::ORBIT,("orbit",true)=>op::INSTANCE_ORBIT,
                (_,false)=>op::ATTRACT,(_,true)=>op::INSTANCE_ATTRACT
            };
            let k=num(m,"strength",1.,-1e5,1e5)?;
            n.a=vec4(xyz(m,"origin",[0.;3])?,if what=="repel"{-k}else{k});
            n.b=vec4(xyz(m,"axis",[0.,1.,0.])?,0.);
            if n.b==[0.;4] || framed && matches!(what,"vortex"|"orbit") &&
                n.b[..3].iter().map(|x|x*x).sum::<f32>()<=1e-16 {
                return Err("axis: expected a nonzero axis with usable length".into())
            }
            "origin axis strength frame"
        }
        "curlNoise"=>{
            n.op=op::NOISE;n.a=[num(m,"strength",1.,0.,1e4)?,num(m,"frequency",1.,0.,1000.)?,num(m,"speed",1.,-1000.,1000.)?,0.];
            "strength frequency speed"
        }
        "wind"=>{
            n.op=op::WIND;n.a=vec4(xyz(m,"fallback",[0.;3])?,num(m,"coupling",1.,0.,1000.)?);
            "fallback coupling"
        }
        "vectorField"=>{
            n.op=op::FIELD;
            let dims:Vec3=vector(&m["dimensions"],"dimensions")?;
            if !dims.iter().all(|x|(1.0..=32.0).contains(x)&&x.fract()==0.0){
                return Err("dimensions must be three integers in 1..32".into())
            }
            let count=dims.iter().product::<f32>() as usize;
            if count>32-*next_point{return Err(format!("values: {count} samples exceed {} remaining points after shape and other fields",32-*next_point))}
            n.mode=1+*next_point as u32;
            n.a=vec4(xyz(m,"origin",[0.;3])?,num(m,"spacing",1.,0.0001,1e5)?);
            n.b=vec4(dims,0.);
            for (j,row) in arr(m,"values",count,count)?.iter().enumerate(){
                let v=vector(row,&format!("values[{j}]"))?;
                s.plan.points[i][*next_point]=vec4(v,0.);
                *next_point+=1;
            }
            "origin spacing dimensions values"
        }
        "custom"=>{
            n.op=op::CUSTOM;
            let k=string(m,"module")?;
            n.mode=*s.programs.get(k).ok_or_else(||format!("unknown program {k}"))?;
            "module"
        }
        "followSpline"=>{
            if shape!=6{return Err("followSpline requires shape.type spline".into())}
            n.op=op::FOLLOW;n.a[0]=num(m,"speed",1.,0.,1e4)?;
            n.a[1]=num(m,"offset",0.,0.,1.)?;
            n.mode=flag(m,"loop")? as u32;
            "speed offset loop"
        }
        "sizeOverLife"|"opacityOverLife"|"colorOverLife"|"stretchOverLife"|"dragOverLife"|"rotationOverLife"|"temperatureOverLife"=>{
            n.op=match what{"sizeOverLife"=>op::SIZE,"opacityOverLife"=>op::OPACITY,
                "colorOverLife"=>op::COLOR,"dragOverLife"=>op::DRAG_CURVE,"rotationOverLife"=>op::ROTATION,
                "temperatureOverLife"=>op::TEMPERATURE,_=>op::STRETCH};
            let slot=s.plan.curve_count as usize;
            if slot>=CURVES{return Err(format!("at most {CURVES} lifetime curves"))}
            let mut c=Curve::default();
            c.mode=selector(m,"interpolation","linear step","linear")? | selector(m,"extrapolate","clamp repeat mirror","clamp")?<<1;
            for (j,row) in arr(m,"keys",1,16)?.iter().enumerate(){
                if row.as_array().is_none_or(|keys|keys.len()!=2){return Err(format!("keys[{j}]: expected [age,value]"))}
                c.x[j]=float(&row[0],"age",0.,1.)?;
                if j>0&&c.x[j]<=c.x[j-1]{return Err(format!("keys[{j}]: ages must increase"))}
                let (lo,hi)=match n.op{
                    op::ROTATION=>(-1e5,1e5),op::TEMPERATURE=>(1000.,12000.),op::OPACITY=>(0.,1.),_=>(0.,1000.)
                };
                c.y[j]=if n.op==op::COLOR{color(&row[1])?}else{[float(&row[1],"value",lo,hi)?;4]};
                c.count+=1;
            }
            s.plan.curves[slot]=c;s.plan.curve_count+=1;n.curve=slot as u32+1;
            let samples=(0..=8).map(|j|{let f=j as f32/8.;json!([f,sim::sample_curve(&c,f)])}).collect::<Vec<_>>();
            s.curves.push(json!({"emitter":s.names[i],"module":m["id"],"keys":m["keys"],"samples":samples}));
            "keys interpolation extrapolate"
        }
        _=>return Err(format!("type: unsupported update module {what}"))
    };
    fields(m,&format!("id type param {allowed}"))?;
    if let Some(k)=m.get("param"){
        if matches!(n.op,op::CUSTOM|op::COLLIDE){
            return Err("param not consumed by this module. Bind custom inputs individually".into())
        }
        n.param=s.lookup(k.as_str().ok_or("expected a parameter name")?)?;
        if s.plan.params[n.param as usize-1].kind>3{return Err("expected scalar strength".into())}
    }
    Ok(n)
}
fn collision(s:&mut System,i:usize,m:&Value,n:&mut Module,first:&mut usize)->Check<&'static str>{
    if n.mode&SCENE!=0{
        if n.a[1]>0. && n.a[1]<0.001{return Err("radius: use zero for a ray or 0.001..100 m for a swept sphere".into())}
        let layer=uint(m,"layer",1,1,u32::MAX)?;
        let mask=uint(m,"mask",u32::MAX,1,u32::MAX)?;
        n.b=[(layer&65535) as f32,(layer>>16) as f32,(mask&65535) as f32,(mask>>16) as f32];
        if flag(m,"sensors")?{n.mode|=SENSORS}
        if m.get("ignoreOwner").is_none()||flag(m,"ignoreOwner")?{n.mode|=IGNORE_OWNER}
        return Ok("response surface planeY radius restitution friction fallback maxContacts layer mask sensors ignoreOwner")
    }
    if n.mode&SDF!=0{
        let [x,y,z]:Vec3=vector(&m["dimensions"],"dimensions")?;
        if ![x,y,z].iter().all(|v|(2.0..=31.0).contains(v)&&v.fract()==0.){
            return Err("dimensions: expected three integer sample counts of at least 2".into())
        }
        let count=(x*y*z) as usize;
        let rows=1+count.div_ceil(4);
        if rows>32-*first{return Err(format!("values: {count} scalar distances need {rows} rows, only {} free after shapes and fields",32-*first))}
        n.b=vec4(xyz(m,"origin",[0.;3])?,num(m,"spacing",1.,0.0001,1e5)?);
        n.mode|=(*first as u32)<<GRID_SHIFT;
        let table=&mut s.plan.points[i];
        table[*first]=[x,y,z,0.];
        for (j,v) in arr(m,"values",count,count)?.iter().enumerate(){
            table[*first+1+j/4][j%4]=float(v,&format!("values[{j}]"),-1e5,1e5)?;
        }
        *first+=rows;
        return Ok("response surface planeY radius restitution friction fallback maxContacts origin spacing dimensions values")
    }
    Ok("response surface planeY radius restitution friction fallback maxContacts")
}
