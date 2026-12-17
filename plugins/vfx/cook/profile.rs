//! Translate a checked plan into read-only guest queries. Associate the
//! returned counters with exactly one presentation. Never fill missing data.
use super::*;
use base64::{Engine,engine::general_purpose::STANDARD};
const TOTAL:&str="tick frame live candidates centersInFrame centerDepthPassed alphaSprites additiveSprites zeroOpacity zeroSize outsideView subpixel estimatedQuadPixels sizeClamped softSprites unsupported";
const RENDER:&str="mesh coarseMesh ribbonNodes segments breaks decal light distortion selectedLights suppressedLights linksRejected flame leaf mist water missingAtlas";
const EMITTER:&str="live candidates centerDepthPassed estimatedQuadPixels";
pub fn request(s:&System,a:&Value)->Check<Value>{
    let mut queries=vec![];
    let mut push=|method:&str,args:Value|{
        queries.push(json!({"plugin":"vfx","method":method,"args":args}))
    };
    if a.get("handle").is_some(){
        let handle=uint(a,"handle",0,1,u32::MAX)?;
        push("inspect",json!({"handle":handle}));
        for key in arr(a,"parameters",0,16)?{
            let i=s.lookup(key.as_str().ok_or("expected a parameter name")?)?;
            push("value",json!({"handle":handle,"param":s.plan.params[i as usize-1].key}));
        }
    }else if a.get("parameters").is_some(){return Err("live parameter reads require a handle".into())}
    if s.plan.has_lights(){push("lightStats",json!({}))}
    for index in 0..uint(a,"events",0,0,16)?{push("queuedEvent",json!({"index":index}))}
    let n=uint(a,"particles",0,0,16)?;
    let start=uint(a,"start",0,0,SLOTS as u32-1)?;
    let emitters=if a.get("emitters").is_some(){
        arr(a,"emitters",1,EMITTERS)?.iter().map(|v|s.emitter(v.as_str().ok_or("expected emitter name")?)).collect::<Check<Vec<_>>>()?
    }else{(0..s.plan.emitter_count).collect::<Vec<u32>>()};
    for index in emitters{
        let e=s.plan.emitters[index as usize];
        push("stats",json!({"emitter":e.key}));
        for i in start..(start+n).min(e.capacity){push("particle",json!({"emitter":e.key,"index":i}))}
    }
    if queries.len()>32{return Err("select fewer emitters or particle rows per request (32 calls)".into())}
    let mut ranges=vec![json!({"plugin":"vfx","resource":"counters","x":0,"y":0,"width":384,"height":1})];
    if a.get("grid").is_some(){ranges.push(grid::request(s,a)?)}
    if !s.surfaces.is_empty() || flag(a,"surfaces")? {ranges.push(surfaces::request())}
    Ok(json!({"parts":["renderer","passes","gameplay","camera"],"extensionQueries":queries,
        "gpuRanges":ranges}))
}
fn subset(names:&str,words:&[u32])->Value{
    json!(names.split_whitespace().zip(words.iter()).collect::<BTreeMap<_,_>>())
}
fn counters(s:&System,c:&Value,frame:u32,tick:u32)->Check<Value>{
    if c["unavailable"].is_string(){return Ok(json!({"unavailable":c["unavailable"]}))}
    let raw=if let Some(data)=c["data"].as_str(){
        if c["encoding"]!="base64"||c["byteOrder"]!="little"||c["x"]!=0||c["y"]!=0
            ||c["gpuFrame"]!=frame||c["tick"]!=tick||data.len()!=512{
            return Err("need 384 little-endian bytes at offset 0 from the same frame and tick".into())
        }
        let bytes=STANDARD.decode(data).map_err(|_|"bad counter bytes")?;
        bytes.chunks_exact(4).map(|s|u32::from_le_bytes(s.try_into().unwrap())).collect::<Vec<_>>()
    }else{
        if c["frame"]!=frame||c["tick"]!=tick||c["offset"]!=0{return Err("stale or partial tile readback".into())}
        serde_json::from_value(c["words"].clone()).map_err(|_|"invalid counter readback")?
    };
    if raw.len()!=96||raw[0]!=tick||raw[1]!=frame{return Err("GPU counter frame or tick mismatch".into())}
    let by_emitter=s.names.iter().enumerate().map(|(i,k)|(k,subset(EMITTER,&raw[16+i*4..]))).collect::<BTreeMap<_,_>>();
    Ok(json!({"total":subset(TOTAL,&raw),"render":subset(RENDER,&raw[80..]),"emitters":by_emitter,
        "ageFrames":0,
        "visibleParticles":{"unavailable":"requires a per-row positive-weight test in the visibility sweep"},
        "pixelCoverage":{"unavailable":"center depth samples and projected areas do not measure covered pixels. Use visibility for a private draw sweep"},
        "overdraw":{"unavailable":"projection counters cannot measure overdraw. Inspect drawCoverage on an instrumented frame."}}))
}
pub fn read(s:&System,a:&Value)->Check<Value>{
    let o=&a["observation"];
    let missing=json!({"unavailable":"not requested or unsupported"});
    let live=o.get("stamp").is_some();
    let stamp=if live{&o["stamp"]}else{o};
    let tick=uint(stamp,"tick",u32::MAX,0,u32::MAX-1)?;
    let frame=uint(stamp,if live{"gpuFrame"}else{"frame"},0,1,u32::MAX)?;
    let expected=a.get("requestedTick").and_then(Value::as_u64);
    let rows=if live{&o["gpuRanges"]}else{&o["checks"]};
    let gpu=if let Some(c)=rows.as_array().and_then(|rows|rows.iter().find(|c|c["plugin"]=="vfx"&&c["resource"]=="counters")){
        counters(s,c,frame,tick)?
    }else{missing.clone()};
    let q=&o["extensionQueries"];
    let mut obs=json!({});
    let mut lamps=missing.clone();
    let mut events=vec![];
    let mut particles=vec![];
    let mut params=json!({});
    let mut instances=vec![];
    let mut fuel=0u64;
    let mut samples=0usize;
    if let Some(rows)=q["rows"].as_array(){
        if q["tick"]!=tick||rows.len()>32{return Err("invalid guest query batch".into())}
        for row in rows{
            if row["plugin"]!="vfx"{continue}
            let v=&row["value"];
            if row["tick"]!=tick||v["tick"]!=tick{return Err("expected committed guest queries from this tick".into())}
            fuel=fuel.saturating_add(row["cost"]["fuel"].as_u64().ok_or("missing guest query cost")?);
            samples+=1;
            let args=&row["args"];
            match row["method"].as_str(){
                Some("lightStats")=>lamps=v.clone(),
                Some("queuedEvent")=>events.push(json!({"index":args["index"],"value":v})),
                Some("stats"|"particle")=>{
                    let k=args["emitter"].as_u64().ok_or("missing emitter key")?;
                    let id=s.names.iter().find(|n|key(n) as u64==k).ok_or("query names a different emitter")?;
                    if row["method"]=="stats"{obs[id]=v.clone()}
                    else{particles.push(json!({"emitter":id,"index":args["index"],"value":v}))}
                }
                Some("value")=>{
                    let k=args["param"].as_u64().ok_or("missing parameter key")?;
                    let id=s.params.keys().find(|n|key(n) as u64==k).ok_or("unknown parameter key")?;
                    params[id]=json!({"handle":args["handle"],"value":v});
                    let i=s.params[id] as usize;
                    if v["status"]==sim::ACCEPTED && !s.plan.names(i).is_empty(){
                        let ordinal=v["value"][0].as_f64().filter(|x|*x>=0.&&x.fract()==0.)
                            .ok_or("invalid observed choice ordinal")? as usize;
                        let tag=s.plan.names(i).get(ordinal).ok_or("choice ordinal outside the current plan")?;
                        if v["choice"]!=tag[0]{return Err(format!("params.{id}: observed choice belongs to a different plan"))}
                        params[id]["choice"]=s.definitions[id]["values"][ordinal].clone();
                    }
                },
                Some("inspect")=>instances.push(json!({"handle":args["handle"],"value":v})),
                _=>{}
            }
        }
    }
    let extensions=if live{&o["renderer"]["extensions"]["packages"]}else{&o["passes"]};
    let package=extensions.as_array().and_then(|v|v.iter().find(|k|k["id"]=="vfx"));
    let passes=if let Some(p)=package{
        let mut samples=vec![];
        for stage in arr(p,"passes",0,64)?{
            let timing=&stage["timing"];
            let ms=if live{&timing["gpu"]}else{&stage["gpuMs"]};
            let from=if live{&timing["frame"]}else{&stage["sampleFrame"]};
            let time=if let (Some(ms),Some(stamp))=(ms.as_f64(),from.as_u64()){
                if stamp>frame as u64||ms<0.0{return Err("invalid pass timing".into())}
                json!({"ms":ms,"frame":stamp,"ageFrames":frame as u64-stamp})
            }else{json!({"unavailable":"no completed timestamp sample"})};
            let mut sample=json!({"name":stage["name"],"executed":stage["executed"],"gpu":time});
            if let (Some(v), Some(cap)) = (stage["vertices"].as_u64(),stage["instances"].as_u64()) {
                if v>0 {
                    sample["draw"]=if let Some(n)=stage["submittedInstances"].as_u64() {
                        if n>cap || (stage["executed"]==false && n!=0){return Err("inconsistent submitted draw count".into())}
                        json!({"submittedInstances":n,"submittedVertices":n.checked_mul(v).ok_or("vertex overflow")?,
                            "limit":cap,"rowSource":stage["instanceRows"],"ignoredTailBytes":stage["ignoredTailBytes"]})
                    } else {missing.clone()};
                }
            }
            samples.push(sample);
        }
        let mut graph=json!({"bytes":p["bytes"],"passes":samples,"readbackTruncated":p["truncated"]==true});
        // A shared scene allocation can belong to a different package. Read
        // the variant reported by this package. Never infer it from residency.
        let branch=&p["productVariant"];
        if !branch.is_null(){
            let compatible=match branch["mode"].as_str(){
                Some("absent")=>s.surfaces.is_empty(),
                Some("bound")=>!s.surfaces.is_empty(),
                Some("conservative")=>true,
                _=>false
            };
            if !compatible || branch["version"]!=1 || branch["product"]!="surfaces" || branch["resource"]!="surfaces"{
                return Err("observed productVariant does not match this VFX input".into())
            }
            graph["productVariant"]=json!({"version":1,"product":"surfaces","resource":"surfaces","mode":branch["mode"]});
        }
        graph
    }else{missing.clone()};
    let mut logical=if samples==0{missing}else{json!({"samples":samples,"queryFuel":fuel,
        "instances":instances,"parameters":params,"emitters":obs,"particles":particles})};
    if s.plan.has_lights() && samples!=0{logical["nativeLights"]=lamps}
    if !events.is_empty(){logical["events"]=json!(events)}
    let mut result=json!({"tick":tick,"requestedTick":expected,"exact":expected.map(|t|t==tick as u64),
        "frame":frame,"build":o["build"],"instance":o["instance"],"observed":logical,
        "counters":gpu,"graph":passes,
        "drawCoverage":visibility::coverage(o,tick,frame)?});
    if let Some(table)=rows.as_array().and_then(|v|v.iter().find(|row|row["plugin"]=="vfx" && row["resource"]=="surfaces")){
        result["surfaces"]=surfaces::observe(s,table,tick,frame,live)?;
    }else if !s.surfaces.is_empty(){
        result["surfaces"]=json!({"unavailable":"no material filter table in this observation"});
    }
    if live{
        if let Some(field)=rows.as_array().and_then(|v|v.iter().find(|row|row["plugin"]=="vfx"&&row["resource"]=="fields")){
            result["grid"]=grid::observe(s,field,tick,frame,&result["observed"]["instances"])?;
        }
        // A live instance keeps its launch build even after a plan swap or seek.
        let build=stamp.get("inputBuild").unwrap_or(&o["build"]);
        if (stamp.get("inputRevision").is_some() && !stamp["inputBuild"].is_string())
            || (build!=&o["build"] && !stamp["inputRevision"].is_string()){
            return Err("incomplete live input stamp".into())
        }
        result["revision"]=o["revision"].clone();
        result["inputBuild"]=build.clone();
        result["inputRevision"]=stamp.get("inputRevision").unwrap_or(&o["revision"]).clone();
        if let Some(p)=package{
            result["inputDigest"]=p["inputDigest"].clone();
            result["inputResetTick"]=p["inputResetTick"].clone();
        }
    }
    Ok(result)
}

#[test]
fn active_input_is_distinct_from_launch() -> Check<()> {
    let system=lower::compile(&assets::preset("waterfall")?)?;
    let mut frame=json!({"observation":{"build":"A","revision":"r1","stamp":{"tick":39,"gpuFrame":7},
        "renderer":{"extensions":{"packages":[{"id":"vfx","inputDigest":"sample","inputResetTick":31,"passes":[]}]}}}});
    let original=read(&system,&frame)?;
    assert_eq!(original["inputBuild"],"A");
    assert_eq!(original["inputRevision"],"r1");
    frame["observation"]["stamp"]["inputBuild"]=json!("B");
    assert!(read(&system,&frame).is_err());
    frame["observation"]["stamp"]["inputRevision"]=json!("r2");
    let changed=read(&system,&frame)?;
    assert_eq!(changed["build"],"A");
    assert_eq!(changed["revision"],"r1");
    assert_eq!(changed["inputBuild"],"B");
    assert_eq!(changed["inputRevision"],"r2");
    assert_eq!(changed["inputDigest"],"sample");
    assert_eq!(changed["inputResetTick"],31);
    frame["observation"]["stamp"]=json!({"tick":10,"gpuFrame":8,"inputBuild":"A"});
    assert_eq!(read(&system,&frame)?["inputRevision"],"r1");
    Ok(())
}
