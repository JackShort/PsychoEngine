//! Plan a shot list for the private WebGPU preview host. The package does
//! not run a browser or choose what gets committed to the game.
use super::*;
const ZERO:Vec4=[0.;4];

pub(super) fn control(s:&System,k:&str,v:&Value)->Check<(u32,Vec4)>{
    let p=&s.plan.params[s.lookup(k)? as usize-1];
    if p.binding!=0{return Err(format!("params.{k} is bound to an automatic input"))}
    let value=match p.kind{
        4=>vector::<4>(v,k)?,5=>color(v)?,
        2=>[u32::from(v.as_bool().ok_or("expected boolean")?) as f32,0.,0.,0.],
        3|CURVE..=DISTANCE_FIELD if v.is_string()=>{
            let i=s.definitions[k]["values"].as_array().and_then(|a|a.iter().position(|x|x==v)).ok_or_else(||format!("params.{k}: unknown choice {}",brief(v)))?;
            [i as f32,0.,0.,0.]
        }
        _=>[float(v,k,p.min[0],p.max[0])?,0.,0.,0.],
    };
    if (0..4).any(|i|value[i]<p.min[i]||value[i]>p.max[i])||
        (matches!(p.kind,1|2)||named(p.kind))&&value[0].fract()!=0.{
        return Err(format!("params.{k}: sample outside declared bounds"))
    }
    Ok((p.key,value))
}
pub(super) fn schedule(s:&System,a:&Value)->Check<Value>{
    let times=a.get("seconds").cloned().unwrap_or_else(||json!([0.25,1,3]));
    let distances=a.get("distancesM").cloned().unwrap_or_else(||json!([3,12,40]));
    let distances=distances.as_array().filter(|v|(1..=8).contains(&v.len())).ok_or("distancesM: expected 1..8 distances")?;
    let times=times.as_array().filter(|v|(1..=36).contains(&v.len())).ok_or("seconds: expected an ascending time list")?;
    let mut sets=vec![a.get("params").cloned().unwrap_or_else(||json!({}))];
    if let Some(map)=a.get("sweep"){
        for (k,t) in obj(map,"sweep")?{
            let values=t.as_array().filter(|v|!v.is_empty()).ok_or("expected a nonempty array per parameter")?;
            if values.len()*sets.len()>16{return Err("expected 1..16 parameter combinations".into())}
            let mut next=vec![];
            for set in sets{
                obj(&set,"params")?;
                for v in values{
                    let mut overrides=set.clone();overrides[k]=v.clone();
                    next.push(overrides);
                }
            }
            sets=next;
        }
    }
    if sets.len()*times.len()*distances.len()>36{return Err("sweep exceeds 36 labelled cells".into())}
    let target=xyz(a,"target",[0.,1.5,0.])?;
    let axis=xyz(a,"direction",[0.,0.,1.])?;
    let len=axis.iter().map(|f|f*f).sum::<f32>().sqrt();
    if len<0.001{return Err("expected nonzero camera direction".into())}
    let fov=num(a,"vfov",56.,5.,160.)?;
    let position=xyz(a,"position",[0.;3])?;
    let seed=uint(a,"seed",0,0,u32::MAX)?;
    let (effect,_)=s.member(a)?;
    let mut series=vec![];
    for set in sets{
        let pairs=obj(&set,"params")?;
        if pairs.len()>4{return Err("a shot supports up to 4 initial parameter overrides".into())}
        let mut params=[0u32;4];let mut values=[ZERO;4];
        let mut labels=vec![];
        for (i,(k,v)) in pairs.iter().enumerate(){
            (params[i],values[i])=control(s,k,v)?;
            if s.plan.param_members[s.params[k] as usize]!=effect{return Err(format!("{k} does not belong to the selected member"))}
            labels.push(format!("{k} {}",brief(v)))
        }
        let controls=labels.join(", ");
        let mut action=json!({"request":1,"seed":seed,"position":position,"owner":null,
            "count":pairs.len(),"params":params,"values":values});
        if effect!=0{action["effect"]=json!(effect)}
        let mut samples=vec![];
        let mut last=0;
        for x in times{
            let t=float(x,"seconds",0.,600.)?;
            let tick=(t*60.).round()as u32;
            if tick<last||(t-tick as f32/60.).abs()>0.0002{
                return Err("sample times must increase on exact 60 Hz boundaries".into())
            }
            last=tick;
            for d in distances{
                let metres=float(d,"distance",0.01,10000.)?;
                let eye:Vec3=std::array::from_fn(|k|target[k]+axis[k]*metres/len);
                let label=format!("{controls}    {t:.2} s    {metres} m");
                if label.len()>120{return Err("preview controls exceed the 120-byte label limit".into())}
                samples.push(json!({"tick":tick,"camera":{"eye":eye,"target":target,"fov":fov},"label":label}))
            }
        }
        series.push(json!({"samples":samples,"state":{"launch":action}}))
    }
    let profile=text(a,"profile","standard")?;
    if !matches!(profile,"standard"|"compact"){return Err("expected standard or compact".into())}
    let resolution=a.get("resolution").cloned().unwrap_or(json!([512,288]));
    let mut ranges=vec![json!({"plugin":"vfx","resource":"counters","offset":0,"bytes":384})];
    if !s.surfaces.is_empty(){
        ranges.push(json!({"plugin":"vfx","resource":"surfaces","offset":0,"bytes":surfaces::BYTES}));
    }
    Ok(json!({"series":series,"columns":distances.len(),"profile":profile,"warmup":uint(a,"warmup",1,0,96)?,
        "resolution":resolution,"jitter":false,"gpuRanges":ranges,
        "candidate":{"exposure":num(a,"exposure",1.,0.1,4.)?}}))
}
