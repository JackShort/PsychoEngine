//! Interpret one checked live observation or sweep tile without resimulating.
use super::*;

const LIMIT:usize=128;

pub fn observed(s:&System,a:&Value,d:&Value)->Check<Value>{
    if let Some(pin)=a.get("expectedInputDigest"){
        if !pin.is_string()||d["inputDigest"]!=*pin{
            return Err("expectedInputDigest does not match the observed VFX input".into())
        }
    }
    if let Some(field)=["seconds","seed","position","params","distancesM","imageHeight","vfov","every"]
        .iter().find(|k|a.get(**k).is_some()){
        return Err(format!("{field}: reference settings cannot change an observation"))
    }
    let cpu=&d["observed"];
    let gpu=&d["counters"];
    let total=&gpu["total"];
    let mut findings=vec![];
    let mut count=0usize;
    let mut note=|scope:&str,rule:&str,path:&str,evidence:Value,check:&str|{
        count+=1;
        if count<=LIMIT{
            findings.push(json!({"scope":scope,"rule":rule,"path":path,"evidence":evidence,"check":check}));
        }
    };
    for row in cpu["instances"].as_array().into_iter().flatten(){
        let v=&row["value"];
        let handle=&row["handle"];
        if v["status"]==sim::EXPIRED{
            note("tick","instance.expired","handle",json!({"handle":handle,"status":v["status"]}),
                "Read the current handle from gameplay or the play receipt.");
        }else if v["status"]==sim::ACCEPTED{
            if v["state"]==sim::PAUSED{
                note("tick","instance.paused","handle",json!({"handle":handle,"state":v["state"]}),
                    "Check the pause command before expecting births.");
            }
            if v["attachmentStatus"].as_u64().is_some_and(|n|n>0){
                note("tick","attachment.unavailable","handle",json!({"handle":handle,"owner":v["ownerKey"],
                    "binding":v["binding"],"status":v["attachmentStatus"]}),
                    "Check the owner, socket or surface at this tick.");
            }
            if v["reducedFlash"]==true{
                note("tick","comfort.reduced","handle",json!({"handle":handle,"reducedFlash":1}),
                    "Inspect the reduced-flash draw tint and renderer selection.");
            }
        }
    }
    // These counts accumulate until reset. A nonzero count says nothing about
    // whether the most recent birth failed. Never label it as a per-frame loss.
    for (i,id) in s.names.iter().enumerate(){
        let stats=&cpu["emitters"][id];
        if stats["status"]!=sim::ACCEPTED{continue}
        let e=&s.plan.emitters[i];
        let path=|suffix:&str|format!("emitters/{id}/{suffix}");
        if stats["requested"]==0&&stats["live"]==0{
            let hint=if e.rate==0.&&e.per_metre==0.&&e.burst_count==0 {
                "Check the parent event subscriptions and explicit bursts for this target."
            }else{
                "Check the active instance, scheduled start, rate, distance and attachment."
            };
            note("cumulative","spawn.inactive",&path("spawn"),json!({"requested":0,"live":0}),hint);
        }
        if let (Some(live),Some(rows))=(stats["live"].as_u64(),gpu["emitters"][id]["live"].as_u64()){
            if live!=rows{
                note("frame","rows.mismatch",&path("render"),json!({"guestLive":live,"gpuLive":rows}),
                    "Check the active plan, input reset and channel publication tick.");
            }
        }
        if stats["live"].as_u64().is_some_and(|n|n>0)&&stats["opacity"].as_f64()==Some(0.){
            let writer=s.info[i]["lastWriter"]["tint"].as_str().unwrap_or("init");
            let inputs=&s.info[i]["appearanceSources"]["alpha"];
            let field=inputs["inspect"].as_str().unwrap();
            note("tick","opacity.zero",&path(field),json!({"meanLiveAlpha":0,"live":stats["live"],"lastWriter":writer,"inputs":inputs}),
                if inputs["zeroFromSource"]==true {
                    "The initial alpha is zero and no program replaces it. Multiplying by a fade cannot make it visible."
                } else {
                    "Inspect the tint source, any program that replaces it, and opacity multipliers including the live instance fade."
                });
        }
        for (slot,field,rule) in [(e.rate_param,"spawn/rate","binding.zeroRate"),(e.width_param,"init/width","binding.zeroWidth")]{
            if slot==0{continue}
            let Some((name,_))=s.params.iter().find(|(_,v)|**v+1==slot) else{continue};
            let p=&cpu["parameters"][name];
            let value=&p["value"];
            if value["status"]==sim::ACCEPTED&&value["value"][0].as_f64()==Some(0.){
                note("tick",rule,&path(field),json!({"param":name,"handle":p["handle"],"value":0}),
                    "Check this handle's binding and target. A zero rate does not prevent bursts or child births.");
            }
        }
        for (field,rule,source,hint) in [
            ("dropped","capacity.exhausted","capacity","Compare peak occupancy and capacity across instances."),
            ("recycled","capacity.recycled","overflow","Check replacement of older particles."),
            ("queueDropped","event.truncated","events","Inspect parent subscriptions and fan-out into this target."),
            ("birthLimited","birth.limit","spawn","Check competing requests against the shared birth and spawn program credit budgets."),
            ("qualityDropped","quality.thinned","fallback","Inspect the instance tier and minimum spawn rate."),
            ("missingAttachments","attachment.missed","space","Inspect the binding and last observed pose."),
            ("castLimited","casts.exhausted","update","Check the per-step scene cast limit."),
            ("surfaceMisses","contact.unavailable","update","Check the contact provider and fallback."),
            ("fieldMisses","field.unavailable","update","Check the field provider and fallback."),
            ("customErrors","module.failed","update","Check custom program inputs and attribute bounds."),
            ("invalidParticles","particle.invalid","update","Check birth and motion values for invalid results.")
        ]{
            if stats[field].as_u64().is_some_and(|n|n>0){
                note("cumulative",rule,&path(source),json!({"counter":field,"value":stats[field]}),hint);
            }
        }
    }
    let lamps=&cpu["nativeLights"];
    if lamps["status"]==sim::ACCEPTED&&lamps["suppressed"].as_u64().is_some_and(|n|n>0){
        note("tick","lights.suppressed","emitters",lamps.clone(),"Check native lamp capacity, policy, output and position before host admission.");
    }
    for (group,field,rule,hint) in [
        ("total","zeroOpacity","draw.transparent","Check tint, fades and comfort on sampled particles."),
        ("total","zeroSize","draw.empty","Check width, stretch and lifetime curves."),
        ("total","outsideView","view.clipped","Check camera framing, clipping planes and particle bounds."),
        ("total","subpixel","projection.subpixel","Check width and distance before screen-size clamps."),
        ("total","sizeClamped","projection.clamped","Compare unclamped size with the renderer limits."),
        ("total","unsupported","draw.unsupported","Check renderer flags and package compatibility."),
        ("render","missingAtlas","atlas.unavailable","Check the atlas binding and fallback appearance."),
        ("render","suppressedLights","screenLight.suppressed","Check the screen light budget for this profile.")
    ]{
        if gpu[group][field].as_u64().is_some_and(|n|n>0){
            note("frame",rule,"emitters",json!({"counter":field,"value":gpu[group][field]}),hint);
        }
    }
    if let (Some(n),Some(passed))=(total["centersInFrame"].as_u64(),total["centerDepthPassed"].as_u64()){
        if passed>n{return Err("more passing depth samples than projected centers".into())}
        if passed<n{
            note("frame","view.centerBehindSurface","emitters",json!({"centersInFrame":n,"centerDepthPassed":passed,"rejected":n-passed}),
                "Inspect a matched render. A center behind a surface does not imply full occlusion.");
        }
    }
    Ok(json!({"version":1,"tick":d["tick"],"frame":d["frame"],"requestedTick":d["requestedTick"],"exact":d["exact"],
        "available":{"guest":cpu["samples"].is_number(),"gpuCounters":total.is_object(),"nativeLights":lamps["status"]==sim::ACCEPTED},
        "limits":["Cumulative counters describe the period since reset.","Frame counts aggregate emitters. Center samples and projected sizes do not measure pixel coverage."],
        "findings":findings,"total":count,"truncated":count>LIMIT}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separate_cumulative_counts_current_tick_and_frame() -> Check<()> {
        let s=lower::compile(&assets::preset("waterfall")?)?;
        let mut words=[0u32;96];
        words[..6].copy_from_slice(&[45,7,3,3,3,1]);
        words[11]=2;
        let mut frame=json!({"preset":"waterfall","requestedTick":44,"observation":{
            "tick":45,"frame":7,"checks":[{"plugin":"vfx","resource":"counters","tick":45,"frame":7,"offset":0,"words":&words[..]}],
            "extensionQueries":{"tick":45,"rows":[
                {"method":"stats","plugin":"vfx","args":{"emitter":key("drops")},"tick":45,
                    "cost":{"fuel":1},"value":{"status":1,"tick":45,"live":1,"opacity":0,"dropped":14}},
                {"method":"value","plugin":"vfx","args":{"param":key("flow"),"handle":257},"tick":45,
                    "cost":{"fuel":1},"value":{"status":1,"tick":45,"value":[0,0,0,0]}}
            ]}
        }});
        let r=execute("explain",&frame,&Files::new())?.0;
        assert!(r.get("measurement").is_none());
        let x=&r["explanation"];
        assert!(x["exact"]==false&&x["tick"]==45&&x["frame"]==7);
        let row=|rule:&str|x["findings"].as_array().unwrap().iter().find(|f|f["rule"]==rule).unwrap();
        assert_eq!(row("capacity.exhausted")["scope"],"cumulative");
        assert_eq!(row("binding.zeroRate")["path"],"emitters/drops/spawn/rate");
        assert_eq!(row("opacity.zero")["scope"],"tick");
        assert_eq!(row("projection.subpixel")["scope"],"frame");
        assert_eq!(row("view.centerBehindSurface")["evidence"]["rejected"],2);
        assert!(x["available"]["nativeLights"]==false);
        frame["observation"]["checks"][0]["tick"]=json!(44);
        assert!(profile::read(&s,&frame).is_err());
        Ok(())
    }

    #[test]
    fn no_assumed_measurements_or_substituted_reference() -> Check<()> {
        let a=json!({"preset":"waterfall","seconds":0.2});
        assert!(execute("explain",&a,&Files::new())?.0["measurement"].is_object());
        let mut a=json!({"preset":"waterfall","observation":{"tick":15,"frame":8}});
        let r=execute("explain",&a,&Files::new())?.0;
        assert_eq!(r["explanation"]["available"]["guest"],false);
        assert_eq!(r["explanation"]["available"]["gpuCounters"],false);
        assert_eq!(r["explanation"]["total"],0);
        a["expectedInputDigest"]=json!("wrong");
        assert!(execute("explain",&a,&Files::new()).is_err());
        a.as_object_mut().unwrap().remove("expectedInputDigest");
        a["seconds"]=json!(1);
        assert!(execute("explain",&a,&Files::new()).is_err());
        Ok(())
    }
}
