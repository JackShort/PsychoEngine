//! Reconstruct a single response from a captured event. No parent object
//! is retained. The child's plan supplies the actual edge and inheritance.
use super::*;

pub(super) fn link(s:&mut System)->Check<()> {
    for (target,child) in s.plan.emitters[..s.names.len()].iter().enumerate() {
        if !sim::requires_event(child){continue}
        let mut routes=vec![];
        let mut seen=BTreeSet::new();
        for (i,e) in s.plan.emitters[..s.names.len()].iter().enumerate(){
            for (j,r) in e.events[..e.event_count as usize].iter().enumerate(){
                if r.target!=target as u32{continue}
                let kind=r.on.min(MODULE_EVENT);
                let key=s.plan.signals[i][j].key;
                // queuedEvent V1 has no edge index or flags. Do not guess
                // which inheritance was in force for a duplicated route.
                if !seen.insert((i,kind,key,r.count)){
                    return Err(format!("emitters.{}.events.{j}: indistinguishable route to {}. Combine counts or split into separate response emitters",s.names[i],s.names[target]))
                }
                let event=&s.info[i]["events"][j];
                routes.push(json!({"emitter":s.names[i],"sourceKey":e.key,"edge":j,"kind":kind,
                    "name":event["name"],"nameKey":key,"count":r.count,"inherit":r.inherit,
                    "tint":r.flags&1!=0,"follow":r.flags&2!=0}));
            }
        }
        if routes.is_empty(){
            return Err(format!("emitters.{}.spawn.modules: particleEvent requires an incoming event",s.names[target]))
        }
        let info=&mut s.info[target]["spawnPrograms"];
        info["requiresEvent"]=json!(true);
        info["routes"]=json!(routes);
        info["inspect"]=json!("previewBirth with expected digest, event from queuedEvent or measurement.events.samples, eventIndex, ordinal and seed");
        info["shader"]=json!("For a particleEvent step, pass trace.birthRandom and birthSample.eventData as arguments five and six of bound_<function>.");
    }
    Ok(())
}

fn required(a:&Value,k:&str,min:u32,max:u32)->Check<u32>{
    a.get(k).ok_or_else(||format!("missing {k}"))?;
    uint(a,k,0,min,max)
}
fn lanes<const N:usize>(v:&Value,k:&str)->Check<[f32;N]>{
    let xs=arr(v,k,N,N)?;
    let mut result=[0.;N];
    for (out,x) in result.iter_mut().zip(xs){
        *out=float(x,k,f32::MIN,f32::MAX)?;
    }
    Ok(result)
}
fn read(v:&Value)->Check<sim::EventView>{
    if v.get("version").is_some(){uint(v,"version",1,1,1)?;}
    if v.get("status").is_some(){uint(v,"status",sim::ACCEPTED,sim::ACCEPTED,sim::ACCEPTED)?;}
    let raw=sim::EventView{
        kind:required(v,"kind",0,MODULE_EVENT)?,
        name:required(v,"name",0,u32::MAX)?,
        emitted:required(v,"emittedTick",0,u32::MAX)?,
        ordinal:required(v,"ordinal",0,u32::MAX)?,
        handle:required(v,"handle",1,u32::MAX)?,
        source:required(v,"emitter",1,u32::MAX)?,
        target:required(v,"target",1,u32::MAX)?,
        count:required(v,"count",1,256)?,
        parent:required(v,"parent",0x80_0000,0x7f7f_ffff)?,
        position:lanes(v,"position")?,normal:lanes(v,"normal")?,
        velocity:lanes(v,"velocity")?,tint:lanes(v,"tint")?,attributes:lanes(v,"attributes")?,
    };
    if v.get("tick").is_some(){
        let tick=required(v,"tick",0,u32::MAX)?;
        if tick.wrapping_sub(raw.emitted)>i32::MAX as u32{return Err("emittedTick is after tick".into())}
    }
    let length2=raw.normal.iter().map(|n|n*n).sum::<f32>();
    if if raw.kind<=1 {(length2-1.).abs()>0.002} else {raw.normal!=[0.;3]}{
        return Err("normal: expected a unit contact normal or zero for a non-contact event".into())
    }
    Ok(raw)
}

pub(super) fn sample(s:&System,args:&Value,i:usize)->Check<Option<sim::Delivery>>{
    let child=&s.plan.emitters[i];
    if !sim::requires_event(child) {
        if args.get("event").is_some()||args.get("eventIndex").is_some() {
            return Err("event: requires a particleEvent stage on this emitter".into())
        }
        return Ok(None)
    }
    if args.get("expected").is_none(){return Err("expected: provide the source digest for event replay".into())}
    if args.get("position").is_some(){return Err("position: birth comes from event.position".into())}
    required(args,"ordinal",0,u32::MAX)?;
    let event=args.get("event").ok_or("event: supply a queuedEvent V1 snapshot or measurement.events sample")?;
    let raw=read(event).map_err(|why|format!("event.{why}"))?;
    let index=required(args,"eventIndex",0,raw.count-1)?;
    if raw.target==child.key{
        for (source,e) in s.plan.emitters[..s.names.len()].iter().enumerate(){
            if e.key!=raw.source{continue}
            for j in 0..e.event_count as usize{
                if let Some(d)=sim::Delivery::new(&s.plan,source,j,index,&raw){return Ok(Some(d))}
            }
        }
    }
    Err(format!("event: no matching emitter, target, kind, name and count. Check emitters.{}.spawnPrograms.routes",s.names[i]))
}
