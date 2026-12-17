use super::*;
#[derive(Default)]
struct Events { groups:u32, samples:Vec<Value> }
impl Events {
    fn record(&mut self,row:&sim::EventView){
        self.groups+=1;
        if self.samples.len()<16{
            self.samples.push(json!({"kind":row.kind,"name":row.name,"emittedTick":row.emitted,"ordinal":row.ordinal,
                "handle":row.handle,"emitter":row.source,"target":row.target,
                "parent":row.parent,"count":row.count,"position":row.position,
                "normal":row.normal,"velocity":row.velocity,"tint":row.tint,"attributes":row.attributes}));
        }
    }
    fn report(self)->Value{
        json!({"version":1,"admittedGroups":self.groups,
            "truncated":self.groups as usize>self.samples.len(),"samples":self.samples})
    }
}
pub fn measure(s:&System,a:&Value)->Check<Value>{
    let seconds=num(a,"seconds",4.,1./60.,60.)?;
    let ticks=(seconds*60.).round() as u32;
    let seed=uint(a,"seed",0,0,u32::MAX)?;
    let position=xyz(a,"position",[0.;3])?;
    let mut state=Box::new(sim::State::EMPTY);
    let (effect,effect_seed)=s.member(a)?;
    let handle=state.start(&s.plan,effect,1,seed,position,0).handle;
    if handle==0{return Err("could not create reference instance".into())}
    if let Some(overrides)=a.get("params"){
        for (k,v) in obj(overrides,"params")?{
            let (key,x)=sheet::control(s,k,v)?;
            if state.set(&s.plan,handle,key,x).status!=sim::ACCEPTED{
                return Err(format!("params.{k}: reference rejected {}",brief(v)))
            }
        }
    }
    let mut timeline=vec![];
    let mut events=Events::default();
    let mut responses=Events::default();
    let response_keys=s.plan.emitters[..s.names.len()].iter().enumerate()
        .filter(|(i,e)|s.plan.members[*i]==effect && sim::requires_event(e))
        .map(|(_,e)|e.key).collect::<BTreeSet<_>>();
    let mut first=vec![None;s.names.len()];
    let mut delivered=vec![None;s.names.len()];
    let stride=uint(a,"every",15,1,3600)?.max(ticks.div_ceil(360));
    let mut env=sim::Empty;
    for tick in 1..=ticks{
        state.step(&s.plan,tick,&mut env);
        if s.plan.has_events() || !response_keys.is_empty(){
            for i in 0..state.queued() as usize{
                let Some(row)=state.event(&s.plan,i) else{continue};
                if row.emitted!=tick{continue}
                if row.kind==MODULE_EVENT {events.record(&row)}
                if response_keys.contains(&row.target){responses.record(&row)}
            }
        }
        for i in 0..s.names.len(){
            let q=state.stats(i);
            if first[i].is_none()&&q.contacts>0{first[i]=Some(tick)}
            if delivered[i].is_none()&&q.child_births>0{delivered[i]=Some(tick)}
        }
        if tick%stride==0||tick==1||tick==ticks{
            let row=(0..s.names.len()).map(|i|{
                let q=state.stats(i);[q.live,q.requested,q.admitted,q.dropped,q.contacts,q.child_births]
            }).collect::<Vec<_>>();
            timeline.push(json!({"tick":tick,"rows":row}));
        }
    }
    let distances=if a.get("distancesM").is_none(){vec![3.,12.,40.]}
        else{arr(a,"distancesM",1,16)?.iter().map(|v|float(v,"distance",0.01,1e6)).collect::<Check<Vec<_>>>()?};
    let height=uint(a,"imageHeight",540,32,16384)?;
    let vfov=num(a,"vfov",50.,5.,160.)?;
    let factor=height as f32*0.5/(0.5*vfov.to_radians()).tan();
    let mut emitters=BTreeMap::new();
    let mut causes=vec![];
    for (i,label) in s.names.iter().enumerate(){
        if s.plan.members[i]!=effect {continue}
        let q=state.stats(i);
        let e=s.plan.emitters[i];
        let mut cause=|rule:&str,field:&str,value:Value|{
            causes.push(json!({"rule":rule,"path":format!("emitters.{label}.{field}"),"evidence":value}))
        };
        if q.dropped>0{cause("capacity.exhausted","capacity",json!({"requested":q.requested,"dropped":q.dropped,"slots":e.capacity}))}
        if q.birth_limited>0{cause("birth.limit","spawn",json!({"denied":q.birth_limited,"perTick":sim::BIRTH_BUDGET}))}
        if q.surface_misses>0{cause("contact.unavailable","update",json!({"unavailable":q.surface_misses,
            "backend":"fixedTickReference","check":"Use inspect, runtime.query and profile for committed game contacts. Check fallback on each contact module."}))}
        if q.field_misses>0{cause("field.unavailable","update",json!({"unavailable":q.field_misses}))}
        if q.queue_dropped>0{cause("event.truncated","events",json!(q.queue_dropped))}
        if q.requested==0{cause("spawn.inactive","spawn",json!({"rate":e.rate,"param":e.rate_param,"requests":0}))}
        if q.live>0&&q.opacity==0.{
            let inputs=&s.info[i]["appearanceSources"]["alpha"];
            let field=inputs["inspect"].as_str().unwrap().replace('/',".");
            cause("opacity.zero",&field,json!({"live":q.live,"opacity":q.opacity,"inputs":inputs}))
        }
        let widths=distances.iter().map(|d|{let px=q.max_width*factor/d;
            if q.live>0&&px<1.{
                let inputs=&s.info[i]["appearanceSources"]["width"];
                let field=inputs["inspect"].as_str().unwrap().replace('/',".");
                cause("projection.subpixel",&field,json!({"distanceM":d,"maxProjectedPx":px,"modeled":true,"inputs":inputs}))
            }
            json!({"distanceM":d,"maxProjectedPx":px})
        }).collect::<Vec<_>>();
        emitters.insert(label,json!({"key":e.key,"live":q.live,"peak":q.peak,"requested":q.requested,
            "admitted":q.admitted,"dropped":q.dropped,"queueDropped":q.queue_dropped,"deaths":q.deaths,
            "birthLimited":q.birth_limited,"contacts":q.contacts,"firstContacts":q.first_contacts,
            "childBirths":q.child_births,"firstContactTick":first[i],"firstChildTick":delivered[i],
            "queued":q.queued,"delivered":q.delivered,"lastParent":q.last_parent,
            "lastContact":q.last_contact,"lastChild":q.last_child,"boundsMin":q.bounds_min,
            "boundsMax":q.bounds_max,"lifetime":[q.min_life,q.max_life],"meanLiveAlpha":q.opacity,
            "rise":q.rise,"spread":q.spread,"missingAttachments":q.missing_attachments,
            "sceneCasts":state.scene_casts[i][0],"castLimited":state.scene_casts[i][1],
            "surfaceMisses":q.surface_misses,"fieldMisses":q.field_misses,"customErrors":q.custom_errors,
            "invalidParticles":q.invalid_particles,"widthProjection":widths}));
    }
    let mut result=json!({"conditions":{"backend":"fixedTickReference","plugin":env!("CARGO_PKG_VERSION"),"ticks":ticks,"stepHz":60,
            "seed":effect_seed,"member":a["member"],"instanceSeed":seed,"position":position,"params":a["params"],"distancesM":distances,
            "imageHeight":height,"vfov":vfov},
        "emitters":emitters,"causes":causes,"timeline":timeline,"order":s.names,
        "timelineColumns":["live","requested","admitted","dropped","contacts","childBirths"],
        "omissions":["no live scene or view","no external terrain, water, wind, physics scene or pose provider. Embedded fields are sampled locally","GPU timing and pixel coverage unavailable"]});
    if s.plan.has_events(){
        result["moduleEvents"]=events.report();
    }
    if !response_keys.is_empty(){
        result["events"]=responses.report();
        result["events"]["scope"]=json!("Groups targeting a particleEvent program");
    }
    Ok(result)
}
pub fn sample(s:&System,a:&Value)->Check<Value>{
    use sim::SampleError::*;
    if a.get("params").is_some(){return Err("sample.params: static births do not accept live overrides".into())}
    let id=string(a,"emitter")?;
    let ei=s.emitter(id)? as usize;
    let (member,_)=s.member(a)?;
    if s.plan.members[ei]!=member{return Err(format!("emitters.{id}: outside the requested member"))}
    let ordinal=uint(a,"ordinal",0,0,u32::MAX)?;
    let seed=uint(a,"seed",0,0,u32::MAX)?;
    let position=xyz(a,"position",[0.;3])?;
    let ages=arr(a,"ages",1,64)?;
    let mut rows=Vec::with_capacity(ages.len());
    for (j,tick) in ages.iter().enumerate(){
        let n=uint(&json!({"ageTicks":tick}),"ageTicks",0,0,u32::MAX)
            .map_err(|why|format!("ages[{j}]: {why}"))?;
        let row=match sim::sample_motion(&s.plan,ei,seed,ordinal,position,n){
            Ok(p)=>json!({"alive":true,"ageTicks":n,"age":p.body.age,"life":p.body.life,"origin":p.origin,
                "position":p.body.position,"previous":p.body.previous,"velocity":p.body.velocity,"tint":p.tint,
                "width":p.width,"stretch":p.stretch,"rotation":p.body.rotation}),
            Err(Expired)=>json!({"alive":false,"ageTicks":n,"life":s.plan.emitters[ei].life}),
            Err(issue)=>{
                let reason=match issue {
                    Space=>"space: expected world".into(),
                    Dynamic=>"init: requires unbound appearance and zero velocity inheritance".into(),
                    Event=>"events: incoming or outgoing edges require a simulation".into(),
                    Module(k) if s.plan.emitters[ei].modules[k].op>=op::INSTANCE_GRAVITY=>
                        format!("update[{k}].frame: instance requires a pose each tick. Use report for an unrotated reference or particle for live poses"),
                    Module(k)=>format!("update[{k}]: expected constant gravity or unbound appearance"),
                    _=>"position: invalid emitter or out of range".into(),
                };
                return Err(format!("emitters.{id}.{reason}"))
            }
        };
        rows.push(row)
    }
    Ok(json!({"backend":"analytic","emitter":id,"emitterKey":s.plan.emitters[ei].key,
        "ordinal":ordinal,"seed":seed,"tickHz":60,"simulationSteps":0,"allocatedSlots":0,"rows":rows}))
}
