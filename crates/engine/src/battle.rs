//! Agent queries for the battle kit. These read a pinned run or replay exactly
//! the requested portion. None can enqueue a command or change a running game.
use crate::error::{Args,page};
use anyhow::{Context,Result,ensure,bail};
use serde_json::{Value,json};
use world::{BattleSettings,Project,Role,Run,State};

pub fn tune(p:&mut Project,args:&Value)->Result<Value>{
    let mut current=serde_json::to_value(p.battle_settings().map_err(anyhow::Error::msg)?)?;
    let updates=args["parameters"].as_object().context("expected settings object")?;
    for (key,value) in updates{
        if let Some(obj)=value.as_object(){
            let base=current.get_mut(key).and_then(Value::as_object_mut).context("unknown role object")?;
            for (field,number) in obj{
                ensure!(number.is_number(),"settings must be numbers");
                base.insert(field.clone(),number.clone());
            }
        }else{
            ensure!(value.is_number(),"settings must be numbers");
            current[key]=value.clone();
        }
    }
    let params:BattleSettings=serde_json::from_value(current)?;
    params.validate().map_err(anyhow::Error::msg)?;
    let kit=p.kits.get_mut("battle.companies").context("install battle.companies first")?;
    kit["parameters"]=json!(params);
    Ok(json!({"parameters":params,"simulation":p.simulation_id()}))
}
fn selector(s:&State,a:&Value)->Result<Option<usize>>{
    match (a.get("group"),a.opt("entity")){
        (Some(_),Some(_))=>bail!("supply group or entity"),
        (Some(_),None)=>{
            let id=a.int("group",0)?as usize;
            ensure!(id<s.groups.len(),"formation index out of bounds");
            Ok(Some(id))
        },
        (None,Some(id))=>Ok(Some(s.groups.iter().position(|g|g.id==id).context("unknown formation")?)),
        _=>Ok(None)
    }
}
fn links(s:&State,idx:usize)->Value{
    let g=&s.groups[idx];
    let ids=g.indices().map(|k|g.member_id(k)).collect::<Vec<_>>();
    json!({"entity":g.id,"index":idx,"owner":g.owner,"role":g.role,"members":ids,
        "riders":if g.role==Role::Cavalry{ids.iter().map(|key|json!({"rider":key,"mount":format!("mount-{key}")})).collect()}else{Vec::<Value>::new()},
        "vehicle":(g.role==Role::Siege).then(||json!({"id":format!("cart-{}",g.id),"crew":ids,"ready":g.ready_crew(),"abandoned":g.abandoned}))})
}
fn roster(s:&State,include:bool)->Result<Value>{
    s.invariant().map_err(anyhow::Error::msg)?;
    let ids=s.groups.iter().flat_map(|g|g.indices().map(|k|g.member_id(k))).collect::<std::collections::BTreeSet<_>>();
    let mounts=s.groups.iter().filter(|g|g.role==Role::Cavalry).map(|g|g.count).sum::<usize>();
    let siege=s.groups.iter().filter(|g|g.role==Role::Siege).count();
    let paired=s.groups.iter().filter(|g|g.role==Role::Siege).all(|g|g.count==2);
    ensure!(ids.len()==s.units.len(),"a member has two roster entries");
    let mut summary=json!({"tick":s.tick,"sides":s.counts(),"people":ids.len(),"uniqueIds":ids.len(),"identityDigest":world::fingerprint(&ids),
        "groups":s.groups.len(),"riderMountLinks":mounts,"siegeGroups":siege,"crewPairs":paired,
        "digest":s.digest(),"outcome":s.result});
    if include{summary["links"]=Value::Array((0..s.groups.len()).map(|i|links(s,i)).collect())}
    Ok(summary)
}
fn formation(s:&State,id:usize)->Value{
    let g=&s.groups[id];
    let mut rank=0;let mut sum=0;let mut max=0;let mut nearby=0;
    let members=g.indices().map(|index|{
        let u=&s.units[index];
        let slot=if u.alive(){
            let p=g.slot(rank);rank+=1;
            let d=u.p.dist(p);sum+=d;max=max.max(d);
            if d<=g.spacing{nearby+=1}
            Some(json!({"target":p,"errorCm":d}))
        }else{None};
        json!({"id":g.member_id(index),"index":index,"position":u.p,"slot":slot,"health":u.health,
            "state":if u.alive(){g.state()}else{"out"},"outTick":(!u.alive()).then_some(u.out_at)})
    }).collect::<Vec<_>>();
    let mut v=links(s,id);
    v["members"]=json!(members);
    v["tick"]=json!(s.tick);
    v["formation"]=json!(g);
    v["units"]=json!("cm");
    v["status"]=json!(g.state());
    v["cohesion"]=json!((rank>0).then(||nearby as f32/rank as f32));
    v["meanSlotErrorCm"]=json!((rank>0).then(||sum as f32/rank as f32));
    v["maxSlotErrorCm"]=json!((rank>0).then_some(max));
    v["blockedTicks"]=json!(g.blocked_ticks(s.tick));
    v
}
fn player_orders(run:&Run,group:Option<usize>)->Vec<Value>{
    let receipts=run.receipts.iter().map(|v|(&v.id,v)).collect::<std::collections::BTreeMap<_,_>>();
    run.inputs.values().flatten().filter(|c|group.is_none_or(|i|c.groups.contains(&i))).map(|cmd|{
        let receipt=receipts.get(&cmd.id);
        json!({"tick":cmd.tick,"command":cmd,"ai":false,"accepted":receipt.map(|r|r.accepted),
            "reason":receipt.map_or("pending",|r|r.reason.as_str()),"perGroup":receipt.map(|r|&r.per_group)})
    }).collect()
}
fn timeline(run:&Run,group:Option<usize>,a:&Value)->Result<Vec<Value>>{
    let subject=match a.opt("member"){
        Some(key)=>Some(run.state.groups.iter().flat_map(|g|g.indices().map(move|k|(g,k)))
            .find(|(g,k)|g.member_id(*k)==key).map(|(_,k)|k).context("unknown member")?),
        None=>None
    };
    let mut rows=Vec::new();
    for (i,e) in run.events.iter().enumerate(){
        if group.is_some_and(|id|e.group!=Some(id)&&e.other!=Some(id)){continue}
        if let Some(id)=subject{
            if !e.subject.map_or(e.group==Some(run.state.units[id].group),|k|k==id){continue}
        }
        let mut v=json!(e);
        v["sequence"]=json!(i+1);
        if let Some(g)=e.group.and_then(|k|run.state.groups.get(k)){v["entity"]=json!(g.id)}
        if let Some(k)=e.subject.and_then(|k|run.state.units.get(k).map(|u|(k,u.group))){
            v["member"]=json!(run.state.groups[k.1].member_id(k.0))
        }
        rows.push(v)
    }
    Ok(rows)
}
fn observation(s:&State,idx:usize)->Value{
    let g=&s.groups[idx];
    let mut choices=s.groups.iter().enumerate().filter(|(_,target)|target.owner!=g.owner&&target.ready()).map(|(id,target)|{
        (s.rank_target(idx,id,true),id,target)
    }).collect::<Vec<_>>();
    choices.sort_by_key(|(rank,_,_)|*rank);
    let choices=choices.into_iter().map(|((score,tiebreak),index,target)|json!({
        "group":index,"entity":target.id,"distanceCm":g.center.dist(target.center),"score":score,"tieBreak":tiebreak,
        "owner":target.owner,"active":target.active,"center":target.center
    })).collect::<Vec<_>>();
    json!({"observedTick":s.tick,"seed":s.seed,"formation":g.id,"owner":g.owner,"center":g.center,
        "lastOrder":g.last_order,"cooldown":g.cooldown,"status":g.state(),"goal":g.goal,"morale":g.morale,
        "eligible":choices,"rank":"distanceSquared + seeded variation, incumbent discount, seeded tie break"})
}
fn replay(run:&Run,group:Option<usize>,op:&str,from:u32,to:u32)->Result<Vec<Value>>{
    ensure!(from>0&&to>=from&&to<=run.state.tick,"choose committed ticks between 1 and {}",run.state.tick);
    let mut replay=run.branch(from-1).map_err(anyhow::Error::msg)?;
    for c in run.inputs.range(from..=to).flat_map(|(_,v)|v){replay.enqueue(c.clone()).map_err(anyhow::Error::msg)?;}
    replay.trace_turns(true);
    let mut rows=Vec::new();
    for tick in from..=to{
        let before=(op=="battle.decisions"&&tick%replay.state.battle.planner_interval==0).then(||replay.state.clone());
        replay.step().map_err(anyhow::Error::msg)?;
        let turn=replay.trace().context("audit stopped before a commit")?;
        if op=="battle.contributions"{
            for c in &turn.contributions{
                if group.is_some_and(|id|id!=c.source&&id!=c.target){continue}
                let mut v=json!(c);v["tick"]=json!(tick);rows.push(v);
            }
        }else{
            for r in &turn.orders{
                if group.is_some_and(|id|!r.command.groups.contains(&id))||op=="battle.decisions"&&!r.ai{continue}
                let mut v=json!(r);
                v["tick"]=json!(tick);
                if let Some(s)=&before{
                    let mut saw=observation(s,r.command.groups[0]);
                    for choice in saw["eligible"].as_array_mut().unwrap(){
                        choice["selected"]=json!(choice["group"].as_u64()==r.command.target.map(|id|id as u64));
                        choice["reason"]=json!(if choice["selected"]==true{"lowest_rank"}else if r.command.target.is_none(){"not_targeted"}else{"higher_rank"});
                    }
                    v["observation"]=saw;
                }
                rows.push(v)
            }
        }
        ensure!(rows.len()<=65536,"too many events, narrow the tick window or select a group")
    }
    if to==run.state.tick{ensure!(replay.state==run.state,"diagnostic replay diverged")}
    Ok(rows)
}
pub fn inspect(run:&Run,version:u32,op:&str,a:&Value)->Result<Value>{
    let state=&run.state;
    let group=selector(state,a)?;
    if op=="battle.roster"{return roster(state,a.flag("links"))}
    if op=="battle.formation"{return Ok(formation(state,group.context("supply group or entity")?))}
    let to=a.int("to",state.tick)?;
    let from=a.int("from",if matches!(op,"battle.contributions"|"battle.decisions"){to.saturating_sub(119).max(1)}else{0})?;
    let mut rows=match op{
        "battle.orders" if !a.flag("includeAi")=>player_orders(run,group),
        "battle.timeline"=>timeline(run,group,a)?,
        "battle.orders"|"battle.decisions"|"battle.contributions" if state.tick==0&&to==0=>vec![],
        "battle.orders"|"battle.decisions"|"battle.contributions"=>replay(run,group,op,from.max(1),to)?,
        _=>bail!("unknown battle query")
    };
    let pending=op=="battle.orders"&&!a.flag("includeAi")&&a.get("to").is_none();
    rows.retain(|row|row["tick"].as_u64().is_some_and(|t|t>=from as u64&&(pending||t<=to as u64)));
    let mut query=a.clone();query.as_object_mut().unwrap().remove("cursor");
    let key=format!("{}:{}:{}:{}",a.text("run")?,version,op,&world::fingerprint(&query)[..12]);
    let mut out=page(rows,&key,a)?;
    out["tick"]=json!(state.tick);out["digest"]=json!(state.digest());
    Ok(out)
}
