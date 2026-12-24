use super::*;

pub fn compile(doc:&Value)->Check<System>{
    if doc.get("members").is_some(){library::compile(doc)}else if resolve::needed(doc){
        Ok(resolve::validated(doc)?.1)
    }else{single(doc)}
}
pub fn single(doc:&Value)->Check<System>{
    with_variants(doc,resolve::Variants::new())
}
pub fn with_variants(doc:&Value,variants:resolve::Variants)->Check<System>{
    fields(doc,"schema id seed seedPolicy params emitters modules duration loop period quality bounds graphics description parent overrides units")?;
    uint(doc,"schema",1,1,1)?;
    let id=name(string(doc,"id")?)?;
    let mut s=System{plan:Box::default(),variants,usage:BTreeMap::new(),resources:vec![],members:vec![],definitions:doc["params"].clone(),params:BTreeMap::new(),names:Vec::new(),programs:BTreeMap::new(),grids:BTreeMap::new(),
        display:BTreeMap::new(),surfaces:BTreeMap::new(),modules:vec![],info:vec![],curves:vec![],warnings:vec![],slots:0};
    s.plan.magic=MAGIC;
    s.plan.key=key(id);
    s.plan.seed=uint(doc,"seed",1,0,u32::MAX)?;
    s.plan.flags=u32::from(flag(doc,"loop")?);
    if let Some(units)=doc.get("units"){
        fields(units,"distance time velocity angular up color")?;
        for (k,expected) in [("distance","m"),("time","s"),("velocity","m/s"),("angular","rad"),("up","+Y"),("color","linear")]{
            if text(units,k,expected)?!=expected{return Err(format!("units.{k} must be {expected}"))}
        }
    }
    if let Some(bounds)=doc.get("bounds"){
        fields(bounds,"min max")?;
        let a:Vec3=vector(&bounds["min"],"bounds.min")?;
        let b:Vec3=vector(&bounds["max"],"bounds.max")?;
        if (0..3).any(|i|a[i]>=b[i]){return Err("bounds.max must exceed bounds.min on every axis".into())}
    }
    if let Some(entries)=doc.get("params"){
        let map=obj(entries,"params")?;
        if map.len()>16{return Err("params: expected at most 16".into())}
        for (i,(label,d)) in map.iter().enumerate(){
            name(label)?;
            let p=parameter(label,d).map_err(|e|format!("params.{label}.{e}"))?;
            if s.plan.params[..i].iter().any(|v|v.key==p.key){return Err(format!("parameter key conflict on {label}"))}
            s.plan.params[i]=p;
            if named(p.kind){
                let book=&mut s.plan.choices;
                let values=arr(d,"values",1,256)?;
                book.ranges[i]=[book.used,values.len() as u32];
                let mut keys=BTreeSet::new();
                for v in values{
                    let bytes=crate::sha256::digest(v.as_str().unwrap().as_bytes());
                    let tag:[u32;3]=std::array::from_fn(|j|u32::from_le_bytes(bytes[4*j..4*j+4].try_into().unwrap()));
                    if tag[0]==0||!keys.insert(tag[0]){
                        return Err(format!("params.{label}.values: choice key collision on {v}, rename the option"))
                    }
                    book.labels[book.used as usize]=tag;
                    book.used+=1;
                }
            }
            s.params.insert(label.clone(),i as u32);
        }
        s.plan.param_count=map.len() as u32;
    }
    for (i,def) in arr(doc,"modules",0,PROGRAMS)?.iter().enumerate(){
        let label=name(string(def,"id")?)?;
        if s.programs.insert(label.into(),i as u32).is_some(){return Err(format!("modules.{label}: duplicate ID"))}
        let linked=compiler::bind(def,&doc["params"])?;
        let (program,report)=compiler::compile(&linked).map_err(|e|format!("modules.{label}.{e}"))?;
        s.plan.programs[i]=program;s.modules.push(report);
    }
    s.plan.program_count=s.programs.len() as u32;
    let seed_flag=FIXED_SEED*selector(doc,"seedPolicy","instance fixed","instance")?;
    let quality_flag=FIXED_QUALITY*selector(doc,"quality","adaptive fixed","adaptive")?;
    let emitters=arr(doc,"emitters",1,EMITTERS)?;
    for row in emitters{
        let label=name(string(row,"id")?)?;
        if s.names.iter().any(|t|key(t)==key(label)){return Err(format!("emitters.{label}: duplicate ID or key"))}
        s.names.push(label.into())
    }
    s.plan.emitter_count=emitters.len() as u32;
    for (i,r) in emitters.iter().enumerate(){
        let label=s.names[i].clone();
        let mut e=emitter(&mut s,i,r,doc).map_err(|e|format!("emitters.{label}.{e}"))?;
        if let Some(def)=r.get("presentation"){
            presentation::compile(&mut s,i,&e,def)
                .map_err(|e|format!("emitters.{label}.presentation: {e}"))?;
        }
        e.flags|=seed_flag|quality_flag;
        s.slots=s.slots.checked_add(e.capacity).filter(|&total|total<=MAX_SLOTS)
            .ok_or_else(||format!("emitters.{label}.capacity: aggregate exceeds {MAX_SLOTS} slots"))?;
        s.plan.emitters[i]=e;
    }
    for (i,r) in emitters.iter().enumerate(){
        let label=s.names[i].clone();
        let e=s.plan.emitters[i];
        birth::describe(&mut s,i,&e,&r["spawn"]).map_err(|e|format!("emitters.{label}.{e}"))?;
    }
    signals::link(&mut s,doc,emitters)?;
    response::link(&mut s)?;
    if s.plan.choices.used!=0{s.plan.magic=CHOICE_MAGIC}
    usage(&mut s,doc)?;
    let mut reach=[0u32;EMITTERS];
    let mut rates=[0f32;EMITTERS];
    let mut indegree=[0u32;EMITTERS];
    for (i,e) in s.plan.emitters.iter().enumerate(){
        rates[i]=e.rate*if e.rate_param==0{1.}else{s.plan.params[e.rate_param as usize-1].max[0]};
        for event in &e.events[..e.event_count as usize]{
            reach[i]|=1<<event.target;
            indegree[event.target as usize]+=1;
        }
    }
    for j in 0..emitters.len(){
        for i in 0..emitters.len(){if reach[i]&(1<<j)!=0{reach[i]|=reach[j]}}
    }
    for i in 0..emitters.len(){
        if reach[i]&(1<<i)!=0{return Err(format!("emitters.{}.events: cyclic child graph",s.names[i]))}
    }
    for _ in emitters{
        let i=indegree[..emitters.len()].iter().position(|n|*n==0).ok_or("cyclic child graph")?;
        let e=&s.plan.emitters[i];
        let estimate=(rates[i]*e.life).ceil();
        s.info[i]["estimatedRate"]=json!(rates[i]);
        s.info[i]["lifetimeCapacityEstimate"]=json!(estimate);
        indegree[i]=u32::MAX;
        if s.info[i]["spawnPrograms"]["writesLifetime"]==true{
            s.info[i]["lifetimeCapacityEstimate"]=Value::Null;
            s.warnings.push(json!({"rule":"capacity.dynamicLife","path":format!("emitters.{}.spawn.modules",s.names[i]),
                "basis":"A birth module writes life. Use a fixed-seed report to measure peak occupancy."}));
        }else if estimate>e.capacity as f32{
            s.warnings.push(json!({"rule":"capacity.risk","path":format!("emitters.{}.capacity",s.names[i]),
                "slots":e.capacity,"estimated":estimate,"basis":"rate × lifetime, one event per edge, excludes bursts, repeated crossings and early death"}))
        }
        for ev in &e.events[..e.event_count as usize]{
            let k=ev.target as usize;
            rates[k]+=rates[i]*ev.count as f32;
            indegree[k]-=1;
        }
    }
    if !sim::valid(&s.plan){return Err("compiled plan violates the runtime layout or value bounds".into())}
    Ok(s)
}
fn parameter(label:&str,d:&Value)->Check<Param>{
    fields(d,if d["type"]=="asset"{"type kind unit default values affects binding smooth"}
        else{"type unit min max default smooth binding values affects"})?;
    if let Some(unit)=d.get("unit"){
        if unit.as_str().is_none_or(|s|s.is_empty()||s.len()>48||s.chars().any(char::is_control)){return Err("expected unit label".into())}
    }
    let kind=if d["type"]=="asset"{SPLINE+selector(d,"kind","spline mask mesh vectorField distanceField","")?}
        else{selector(d,"type","number integer boolean enum vector color curve gradient","number")?};
    let mut p=Param{key:key(label),kind,
        binding:selector(d,"binding","manual age speed distance wind windSpeed","manual")?,
        smooth:num(d,"smooth",0.,0.,3600.)?,..Default::default()};
    if (matches!(p.kind,1|2)||named(p.kind))&&(p.smooth>0.||p.binding>0){return Err("discrete parameters need manual, unsmoothed values".into())}
    if p.binding!=0 && p.kind!=if p.binding==4{4}else{0}{
        return Err("wind requires vector. Age, speed, distance and windSpeed require number".into())
    }
    match p.kind{
        2=>{p.max[0]=1.;p.default[0]=u32::from(flag(d,"default")?) as f32}
        3|CURVE..=DISTANCE_FIELD=>{
            if p.kind>=CURVE&&(d.get("min").is_some()||d.get("max").is_some()){return Err("resource choices use values, not numeric bounds".into())}
            let values=arr(d,"values",1,if p.kind==3{256}else{32})?;
            let mut seen=BTreeSet::new();
            for v in values{if !seen.insert(v.as_str().ok_or("choice labels must be strings")?){return Err("duplicate choice label".into())}}
            p.default[0]=values.iter().position(|a|a==&d["default"]).ok_or("default must name a declared choice")? as f32;
            p.max[0]=values.len() as f32-1.;
        }
        4|5=>{
            p.max=if p.kind==5{[256.,256.,256.,1.]}else{[100000.;4]};
            if p.kind==4{p.min=[-100000.;4]}
            if let Some(a)=d.get("min"){p.min=vector(a,"min")?}
            if let Some(b)=d.get("max"){p.max=vector(b,"max")?}
            p.default=if p.kind==5{color(&d["default"])?}else{vector(&d["default"],"default")?};
        }
        _=>{
            p.min[0]=float(&d["min"],"min",-1e6,1e6)?;
            p.max[0]=float(&d["max"],"max",p.min[0],1e6)?;
            p.default[0]=float(&d["default"],"default",p.min[0],p.max[0])?;
            if p.kind==1 && [p.min[0],p.max[0],p.default[0]].iter().any(|x|x.fract()!=0.){return Err("expected integer bounds and default".into())}
        }
    }
    if (0..4).any(|i|p.min[i]>p.default[i]||p.default[i]>p.max[i]){return Err("default outside declared bounds".into())}
    Ok(p)
}
fn multiplier(s:&System,v:&Value,k:&str,default:f32)->Check<(f32,u32)>{
    if !v[k].is_object(){return Ok((num(v,k,default,0.,1e7)?,0))}
    let x=&v[k];
    fields(x,"param scale")?;
    let index=s.lookup(string(x,"param")?)?;
    let param=s.plan.params[index as usize-1];
    if param.kind>3||param.min[0]<0.{return Err(format!("{k}.param: expected nonnegative scalar multiplier"))}
    Ok((num(x,"scale",1.,0.,1e7)?,index))
}
fn emitter(s:&mut System,i:usize,r:&Value,doc:&Value)->Check<Emitter>{
    fields(r,"id space init spawn start duration period capacity overflow shape render update events fallback presentation description")?;
    let mut e=Emitter{key:key(&s.names[i]),first:s.slots,capacity:uint(r,"capacity",0,1,MAX_SLOTS)?,
        flags:selector(r,"space","world local","world")? | selector(r,"overflow","drop replaceOldest","drop")?<<1,
        start:seconds(r,"start")?,duration:seconds(r,"duration")?,period:seconds(r,"period")?,..Default::default()};
    if r.get("duration").is_none(){e.duration=seconds(doc,"duration")?}
    if r.get("period").is_none(){e.period=seconds(doc,"period")?}
    let spawn=&r["spawn"];
    fields(spawn,"rate perMetre bursts eventOnly inherit teleport bridge modules")?;
    (e.rate,e.rate_param)=multiplier(s,spawn,"rate",0.)?;
    e.per_metre=num(spawn,"perMetre",0.,0.,1e6)?;
    e.teleport=num(spawn,"teleport",10.,0.,1e5)?;
    e.inherit=num(spawn,"inherit",0.,-16.,16.)?;
    if flag(spawn,"bridge")?{e.flags|=4}
    for (j,b) in arr(spawn,"bursts",0,8)?.iter().enumerate(){
        fields(b,"time count")?;
        e.bursts[j]=[seconds(b,"time")?,uint(b,"count",0,1,MAX_SLOTS)?];
        e.burst_count+=1;
    }
    if flag(spawn,"eventOnly")?&&(e.burst_count!=0||e.per_metre>0.||e.rate>0.){
        return Err("spawn.eventOnly conflicts with continuous and scheduled births".into())
    }
    if flag(doc,"loop")? && e.period==0 {e.period=e.duration}
    if e.period>0 && e.duration>e.period{return Err("duration cannot exceed period".into())}
    for b in &e.bursts[..e.burst_count as usize]{
        if (e.duration!=0&&b[0]>=e.duration)||(e.period!=0&&b[0]>=e.period){
            return Err(format!("spawn.bursts: tick {} outside emission window",b[0]))
        }
    }
    if let Some(x)=r.get("shape"){
        let mut points=[[0.;4];32];
        shape(s,&mut e,x,&mut points).map_err(|e|format!("shape.{e}"))?;
        s.plan.points[i]=points;
    }
    if let Some((name,variants))=s.variants.get(&(s.names[i].clone(),String::new())).cloned(){
        let slot=s.lookup(&name)?;
        s.plan.choices.shapes[i]=slot;
        let count=e.point_count as usize;
        if count*variants.len()>32{return Err(format!("shape.asset.{name}: all variants must fit 32 points"))}
        for (ordinal,x) in variants.iter().enumerate().skip(1){
            let mut next=Emitter::default();
            let mut points=[[0.;4];32];
            shape(s,&mut next,x,&mut points).map_err(|e|format!("shape.asset.{name}[{ordinal}]: {e}"))?;
            if next.shape!=e.shape||next.point_count!=e.point_count{return Err(format!("shape.asset.{name}[{ordinal}]: expected the same shape and {count} points"))}
            s.plan.points[i][ordinal*count..(ordinal+1)*count].copy_from_slice(&points[..count]);
        }
    }
    let init=&r["init"];
    fields(init,"life velocity spread width tint stretch scalePosition")?;
    if let Some(x)=init.get("scalePosition"){
        fields(x,"param")?;
        let index=s.lookup(string(x,"param")?)?;
        let param=s.plan.params[index as usize-1];
        if param.kind>1||param.min[0]<0.||param.max[0]>1024.{
            return Err("init.scalePosition.param: expected scalar bounded within 0..1024".into())
        }
        e.flags|=index<<8;
    }
    e.life=float(&init["life"],"init.life",1./60.,3600.)?;
    e.velocity=xyz(init,"velocity",[0.;3])?;
    e.spread=xyz(init,"spread",[0.;3])?;
    if e.spread.iter().any(|v|*v<0.){return Err("init.spread: negative extent".into())}
    (e.width,e.width_param)=multiplier(s,init,"width",0.12)?;
    e.stretch=num(init,"stretch",1.,0.,128.)?;
    e.tint=[1.;4];
    if let Some(t)=init.get("tint"){
        if t.is_object(){
            e.tint_param=s.lookup(string(t,"param")?)?;
            if s.plan.params[e.tint_param as usize-1].kind!=5{return Err("init.tint.param: expected a color parameter".into())}
        }else{e.tint=color(t)?}
    }
    for (j,event) in arr(r,"events",0,8)?.iter().enumerate(){
        let mut on=selector(event,"on","firstContact contact death birth module","firstContact")?;
        if on==MODULE_EVENT{
            fields(event,"on emit count inherit tint follow version name module attribute crossing threshold copy")?;
            on+=j as u32;
        }else{
            fields(event,"on emit count inherit tint follow")?;
        }
        e.events[j]=Event{on,
            target:s.emitter(string(event,"emit")?)?,count:uint(event,"count",1,1,256)?,
            inherit:num(event,"inherit",0.,-16.,16.)?,flags:flag(event,"tint")? as u32 | (flag(event,"follow")? as u32)<<1};
        e.event_count+=1;
    }
    let (main,passes,light,filter,soft_fade)=render(r)?;
    e.render=main;
    e.soft_fade_distance=soft_fade;
    if let Some(spec)=light{
        s.plan.magic=LIGHT_MAGIC;
        s.plan.lights[i]=spec;
        e.flags|=NATIVE_LIGHT;
    }
    let mut fallback=Value::Null;
    if let Some(lod)=r.get("fallback"){
        fields(lod,"through render minimumRatePercent trailPercent")?;
        let (draw,choices,_,_,_)=render(lod).map_err(|x|format!("fallback.{x}"))?;
        if draw&63!=1&&draw&63!=4{return Err("fallback.render: expected a single sprite or ribbon".into())}
        let through=uint(lod,"through",1,0,2)?;
        let floor=uint(lod,"minimumRatePercent",0,0,100)?;
        let tail=uint(lod,"trailPercent",100,1,100)?;
        if tail<100&&draw&4==0{return Err("fallback.trailPercent requires a ribbon".into())}
        e.render|=draw<<16;
        e.flags|=through<<5|floor<<16|tail<<24;
        fallback=json!({"through":through,"minimumRatePercent":floor,"trailPercent":tail,
            "renderers":choices,"flags":draw,"policy":"committed instance tier, inclusive"});
    }
    let writers=behavior::lower(s,i,&mut e,r)?;
    s.info.push(json!({"id":s.names[i],"key":e.key,"first":e.first,"capacity":e.capacity,
        "order":i,"startTick":e.start,"durationTicks":e.duration,"periodTicks":e.period,"renderers":passes,"events":r["events"],
        "mode":text(r,"space","world")?,"drawScale":init["scalePosition"],"lastWriter":writers,"appearanceSources":appearance::describe(s,&e,r),
        "modules":e.module_count,"flags":main,"fallback":fallback}));
    let forces:Vec<Value>=r["update"].as_array().into_iter().flatten().enumerate().filter_map(|(step,item)| {
        let module=&e.modules[step];
        let frame=match module.op {
            op::GRAVITY|op::ATTRACT|op::VORTEX|op::ORBIT=>"world",
            op::INSTANCE_GRAVITY..=op::INSTANCE_ORBIT=>"instance",
            _=>return None
        };
        Some(json!({"id":item["id"],"type":item["type"],"step":step,
            "frame":frame,"explicit":item.get("frame").is_some()}))
    }).collect();
    if !forces.is_empty(){s.info[i]["forceFrames"]=json!(forces)}
    if let Some(spec)=filter{
        s.info[i]["materialFilter"]=spec.describe(i);
        s.surfaces.insert(i,spec);
    }
    if let Some(spec)=light{
        s.info[i]["flags"]=json!((main&!16)|NATIVE_DRAW);
        s.info[i]["nativeLight"]=json!({"channel":"lamps","lumens":spec.lumens,"radius":spec.radius,
            "priority":spec.priority,"scattering":spec.scattering,"screenFallback":false});
    }
    if soft_fade>0.{
        s.info[i]["softFadeDistance"]=json!(soft_fade);
    }
    Ok(e)
}
fn render(r:&Value)->Check<(u32,Vec<Value>,Option<NativeLight>,Option<surfaces::Filter>,f32)>{
    let mut flags=0;
    let mut passes=vec![];
    let mut light=None;
    let mut filter=None;
    let mut soft_fade:Option<f32>=None;
    for renderer in arr(r,"render",1,6)?{
        let which=selector(renderer,"type","sprite mesh ribbon decal light distortion","sprite")?;
        if which==4 && selector(renderer,"transport","screen native","screen")?==1 {
            fields(renderer,"type transport lumens radius priority scattering")?;
            light=Some(NativeLight{
                lumens:float(&renderer["lumens"],"render.light.lumens",0.,200000.)?,
                radius:float(&renderer["radius"],"render.light.radius",0.1,100.)?,
                priority:uint(renderer,"priority",0,0,u32::MAX)?,
                scattering:num(renderer,"scattering",0.,0.,4.)?,
            });
        }else if which==4{
            fields(renderer,"type appearance soft softFadeDistance align blend emissive transport")?;
        }else if which==3{
            fields(renderer,"type appearance soft softFadeDistance align blend emissive materialFilter")?;
            if let Some(row)=renderer.get("materialFilter"){
                filter=Some(surfaces::parse(row).map_err(|e|format!("render.decal.materialFilter.{e}"))?);
            }
        }else{
            fields(renderer,"type appearance soft softFadeDistance align blend emissive")?;
        }
        if flags & (1<<which)!=0{return Err("render: duplicate renderer".into())}
        flags|=1<<which;
        if selector(renderer,"blend","alpha add","alpha")?!=0{flags|=64}
        if flag(renderer,"emissive")?{flags|=128}
        if flag(renderer,"soft")?{flags|=512}
        if let Some(raw_fade)=renderer.get("softFadeDistance"){
            if renderer.get("soft")==Some(&Value::Bool(false)){
                return Err("render.softFadeDistance requires soft: true (or omitted)".into())
            }
            let dist=float(raw_fade,"render.softFadeDistance",1e-4,1e5)?;
            if soft_fade.is_some_and(|prev|prev!=dist){
                return Err("render: conflicting softFadeDistance values on one emitter".into())
            }
            soft_fade=Some(dist);
            flags|=512;
        }
        flags|=match selector(renderer,"align","camera velocity axis","camera")?{1=>256,2=>1024,_=>0};
        let appearance=selector(renderer,"appearance","generic water flame leaf mist flipbook","generic")?;
        if appearance!=0&&flags&0xf000!=0{return Err("render: only one appearance per emitter".into())}
        flags|=appearance<<12;
        passes.push(renderer["type"].clone())
    }
    Ok((flags,passes,light,filter,soft_fade.unwrap_or(0.)))
}
fn length(a:Vec3,b:Vec3)->f32{(0..3).map(|i|(a[i]-b[i]).powi(2)).sum::<f32>().sqrt()}
fn shape(s:&System,e:&mut Emitter,x:&Value,points:&mut [Vec4;32])->Check<()>{
    fields(x,"type from to at radius scale points weights triangles")?;
    e.shape=selector(x,"type","point line box sphere disc cone spline mask mesh","point")?;
    let (radius,radius_param)=multiplier(s,x,"radius",0.)?;
    let (scale_val,scale_param)=multiplier(s,x,"scale",1.)?;
    if radius_param!=0&&scale_param!=0{
        return Err("specify a parameter binding on either radius or scale, not both".into())
    }
    if radius_param!=0&&!matches!(e.shape,3..=5){
        return Err("radius parameter binding requires shape.type sphere, disc or cone".into())
    }
    e.radius=radius;
    e.shape_scale_param=if radius_param!=0{radius_param}else{scale_param};
    let collapse_static=scale_val==0.&&e.shape_scale_param==0;
    e.shape_scale=if e.shape_scale_param==0&&(scale_val==1.||collapse_static){0.}else{scale_val};
    if matches!(e.shape,1|2|5){
        e.a=vector(&x["from"],"from")?;e.b=vector(&x["to"],"to")?;
    }else{e.a=xyz(x,"at",[0.;3])?}
    let mut total=0.;
    if matches!(e.shape,6|7){
        let rows=arr(x,"points",if e.shape==6{2}else{1},32)?;
        let mut prev=None;
        let weights=if e.shape==7{arr(x,"weights",rows.len(),rows.len())?}else{&[]};
        for (i,row) in rows.iter().enumerate(){
            let pos=vector(row,"point")?;
            let inc=if e.shape==7{float(&weights[i],"weight",0.,1e6)?}else{prev.map_or(0.,|p|length(p,pos))};
            total+=inc;
            points[i]=[pos[0],pos[1],pos[2],total];
            e.point_count+=1;
            prev=Some(pos);
        }
    }
    if e.shape==8{
        for (j,row) in arr(x,"triangles",1,10)?.iter().enumerate(){
            let [a,b,c]:[Vec3;3]=serde_json::from_value(row.clone()).map_err(|_|format!("triangles[{j}]: expected three positions"))?;
            let u:Vec3=std::array::from_fn(|i|b[i]-a[i]);
            let v:Vec3=std::array::from_fn(|i|c[i]-a[i]);
            let cross=[u[1]*v[2]-u[2]*v[1],u[2]*v[0]-u[0]*v[2],u[0]*v[1]-u[1]*v[0]];
            let area=0.5*length(cross,[0.;3]);
            if !(area>0.&&area.is_finite()){return Err(format!("triangles[{j}]: degenerate surface"))}
            total+=area;
            for p in [a,b,c]{
                points[e.point_count as usize]=[p[0],p[1],p[2],total];
                e.point_count+=1;
            }
        }
    }
    if e.shape>=6&&!(total>0.&&total.is_finite()){return Err("expected positive length or total weight".into())}
    if e.shape>=7{for p in &mut points[..e.point_count as usize]{p[3]/=total}}
    if collapse_static{
        e.radius=0.;
        if matches!(e.shape,1|2){
            let mid:Vec3=std::array::from_fn(|k|0.5*(e.a[k]+e.b[k]));
            e.a=mid;e.b=mid;
        }else if e.shape>=6{
            for p in &mut points[..e.point_count as usize]{p[0]=0.;p[1]=0.;p[2]=0.;}
        }
    }
    Ok(())
}
// Identify changes which affect spawn scheduling, particles already alive,
// or both. An explicit claim in the source is a check against actual links.
fn usage(s:&mut System,doc:&Value)->Check<()>{
    for (label,index) in &s.params{
        let slot=index+1;
        let mut spawn=vec![];
        let mut live=vec![];
        for (i,e) in s.plan.emitters[..s.names.len()].iter().enumerate(){
            let id=&s.names[i];
            if doc["emitters"][i]["presentation"]["inputs"].as_object()
                .is_some_and(|map|map.values().any(|x|x["param"]==*label)){
                live.push(format!("emitters.{id}.presentation"))
            }
            if doc["emitters"][i]["presentation"]["grid"]["inputs"].as_object()
                .is_some_and(|map|map.values().any(|x|x["param"]==*label)){
                live.push(format!("emitters.{id}.presentation.grid"))
            }
            if e.rate_param==slot{spawn.push(format!("emitters.{id}.spawn.rate"))}
            if s.plan.choices.shapes[i]==slot || e.shape_scale_param==slot {spawn.push(format!("emitters.{id}.shape"))}
            for (path,bound) in [("width",e.width_param),("tint",e.tint_param),("scalePosition",(e.flags>>8)&255)]{
                if bound==slot{live.push(format!("emitters.{id}.init.{path}"))}
            }
            for (j,m) in e.modules[..e.module_count as usize].iter().enumerate(){
                let bound=(m.op==op::CUSTOM||op::initializer(m.op)) && doc["modules"][m.mode as usize]["inputs"].as_object()
                    .is_some_and(|map|map.values().any(|x|x["param"]==*label));
                if op::initializer(m.op){
                    if bound{
                        let updates=doc["emitters"][i]["update"].as_array().map_or(0,Vec::len);
                        let step=&doc["emitters"][i]["spawn"]["modules"][j-updates];
                        spawn.push(format!("emitters.{id}.spawn.modules.{}",string(step,"id")?));
                    }
                    continue
                }
                let module=&doc["emitters"][i]["update"][j];
                let selected=s.variants.get(&(id.clone(),string(module,"id")?.into())).is_some_and(|(k,_)|k==label);
                if m.param==slot || bound||selected || (m.op==op::FOLLOW&&s.plan.choices.shapes[i]==slot){
                    live.push(format!("emitters.{id}.update.{}",string(module,"id")?))
                }
            }
        }
        let scope=match (spawn.is_empty(),live.is_empty()){
            (true,true)=>"unused",(false,true)=>"new",(true,false)=>"live",(false,false)=>"both"
        };
        if scope=="unused"&&s.plan.params[*index as usize].kind>=CURVE{return Err(format!("params.{label}: bind this resource parameter with asset.param"))}
        if let Some(declared)=doc["params"][label].get("affects"){
            if declared!=scope{return Err(format!("params.{label}.affects: declared {declared}, actual {scope}"))}
        }
        s.usage.insert(label.to_string(),json!({"affects":scope,"new":spawn,"live":live}));
    }
    Ok(())
}
