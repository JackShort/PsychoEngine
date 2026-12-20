//! Resolve ownership and shape before publishing a tick. The enclosing staging
//! transaction is discarded in full on any error.
use super::*;
use crate::{Pos,BodyKind,physics::PhysicsQuery};
use dispatch::Row;
fn target(c:&Value)->Result<Handle>{
    serde_json::from_value(c["target"].clone()).map_err(|_|"expected a typed entity reference".into())
}
fn key(c:&Value)->Result<&str>{
    c["key"].as_str().filter(|k|valid_id(k)).ok_or_else(||"expected a stable key".into())
}
fn value<T:serde::de::DeserializeOwned>(v:&Value)->Result<T>{
    serde_json::from_value(v.clone()).map_err(|e|e.to_string())
}
pub(super) fn destroyed(store:&Storage,rows:&[Row])->Result<Set<String>>{
    let mut retired=Set::new();
    let mut active=Set::new();
    // Gather finalizers only for generations present at the read barrier.
    // A birth followed by retirement consumes its generation, but never
    // enters a committed view. Its handlers must not run.
    for row in rows {
        let mut provisional=Set::new();
        for c in &row.commands {
            match c["op"].as_str(){
                Some("spawn")=>{provisional.insert(target(c)?);}
                Some("destroy")=>{
                    let h=target(c)?;
                    if !retired.insert(h.clone()){return Err("duplicate retirement".into())}
                    if !provisional.contains(&h){
                        store.resolve(&h)?;
                        active.insert(h.id);
                    }
                }
                _=>()
            }
        }
    }
    Ok(active)
}
pub(super) struct Changeset<'a>{
    store:&'a mut Storage,game:&'a mut Arcade,nav:&'a Navigation,plan:&'a Plan,stage:&'a Stage,
    step:&'a mut Step,tick:u32,out:&'a mut Value,writes:Set<(String,String)>,retire:Set<String>,
    seed:u32,plugins:crate::plugins::Batch,providers:crate::plugins::simulation::providers::Budget,water:crate::water::Queries<'a>,
    cache:crate::physics::FrameQueries,extensions:crate::plugins::simulation::Budget,
    creators:Map<String,String>,queries:usize,visits:usize,commands:usize,results:Map<String,Value>,
}
impl<'a> Changeset<'a>{
    pub(super) fn new(store:&'a mut Storage,game:&'a mut Arcade,nav:&'a Navigation,plan:&'a Plan,stage:&'a Stage,step:&'a mut Step,tick:u32,seed:u32,out:&'a mut Value,scene:scene::Reservation)->Result<Self>{
        if !out.is_object(){return Err("world step must return an object".into())}
        let mut writes=Set::new();
        if let Some(actors)=out.get("actors"){
            for (id,change) in actors.as_object().ok_or("actors must be a map")?{
                if !store.members.contains_key(id)||stage.actors[id].pool.is_some(){return Err(format!("{id}: pooled actors require live handles"))}
                for k in change.as_object().ok_or("actor intent must be an object")?.keys(){
                    writes.insert((id.clone(),k.clone()));
                }
            }
        }else{out["actors"]=json!({});}
        Ok(Self{seed,plugins:Default::default(),water:Default::default(),store,game,nav,plan,stage,step,tick,out,writes,retire:Set::new(),cache:scene.cache,extensions:scene.extensions,providers:scene.providers,creators:Map::new(),queries:scene.queries,visits:0,commands:0,results:Map::new()})
    }
    fn log(&mut self,kind:&str,detail:Value)->Result<()>{
        if self.step.events.len()>=512{return Err("SDK event budget exceeded".into())}
        self.step.events.push(Event::new(self.tick,kind,None,None,None,&detail.to_string()));Ok(())
    }
    fn module(&self,owner:&str)->Option<&Behavior>{
        self.store.instance(owner).and_then(|inst|self.plan.config.behaviors.get(&inst.module))
    }
    fn controls(&self,owner:&str,id:&str)->Result<()>{
        if owner=="world"||self.creators.get(id).is_some_and(|name|name==owner){return Ok(())}
        let (me,k)=owner.split_once('/').ok_or("invalid owner")?;
        if id==me||self.stage.actors[me].bindings[k].controls.contains(id){return Ok(())}
        Err(format!("no control over {id}"))
    }
    fn allow(&self,owner:&str,k:&str)->Result<()>{
        if self.module(owner).is_some_and(|m|!m.write.contains(k)){return Err(format!("missing write capability for {k}"))}
        Ok(())
    }
    fn reserve(&mut self,id:&str,field:&str)->Result<()>{
        if !self.writes.insert((id.into(),field.into())){return Err(format!("conflicting_write {id}.{field}"))}
        Ok(())
    }
fn change(&mut self,owner:&str,id:&str,v:&Value,required:Option<&str>)->Result<()>{
        for(k,val) in v.as_object().ok_or("change expects an object")?{
            let component=match k.as_str(){
                "translation"|"rotation"|"scale"|"snap"=>"Transform",
                "clip"|"seconds"|"animation"=>"Animation",
                "visible"|"opacity"|"tint"|"emission"=>"Visual",
                "light"=>"Light","emitter"=>"Emitter",
                "enabled"|"velocity"|"angularVelocity"|"impulse"|"force"|"torque"|"actions"|"navigate"|"mass"|"inertia"|"inertiaOrientation"|"centerOfMass"|"massProperties"=>"Body",
                _=>return Err(format!("unknown property {k}")),
            };
            if required.is_some_and(|r|r!=component){return Err(format!("{component}.{k} cannot be set via {required:?}"))}
            self.allow(owner,component)?;
            self.reserve(id,k)?;
            self.out["actors"][id][k]=val.clone();
        }
        Ok(())
    }
    fn component(&mut self,owner:&str,id:&str,op:&str,c:&Value)->Result<()>{
        let k=key(c)?;
        self.allow(owner,k)?;
        if BUILTINS.contains(&k){
            if op!="write"{return Err("runtime add/remove is limited to declared data components".into())}
            if matches!(k,"Light"|"Emitter"){
                let name=k.to_ascii_lowercase();
                if !c["value"].is_object(){return Err(format!("{k} patch must be an object"))}
                self.reserve(id,&name)?;
                self.out["actors"][id][&name]=c["value"].clone();
                return Ok(())
            }
            return self.change(owner,id,&c["value"],Some(k))
        }
        self.reserve(id,&format!("data:{k}"))?;
        let schema=self.plan.config.components.get(k).ok_or_else(||format!("unknown component {k}"))?;
        let data=&mut self.store.members.get_mut(id).ok_or("missing component target")?.components;
        if (op=="add")==data.contains_key(k){return Err(format!("{id}.{k} cannot {op} in its current state"))}
        if op=="remove"{data.remove(k);}else{
            let v=if op=="write"&&schema.kind=="object"{
                let mut merged=data[k].clone();
                for(field,v)in c["value"].as_object().ok_or("object patch required")?{merged[field]=v.clone();}
                merged
            }else{c["value"].clone()};
            data.insert(k.into(),schema.value(&format!("{id}.{k}"),&v)?);
        }
        Ok(())
    }
    fn spawn(&mut self,owner:&str,c:&Value)->Result<()>{
        let h=target(c)?;
        let id=h.id.as_str();
        let pool=c["pool"].as_str().ok_or("a spawn needs a pool name")?;
        if self.module(owner).is_some_and(|m|!m.spawn.contains(pool)){return Err(format!("spawn of {pool} is not declared"))}
        let driver=self.stage.actors.get(id).ok_or("unknown pool slot")?;
        if driver.pool.as_deref()!=Some(pool)||h.world!=self.plan.world||h.generation!=self.store.generations[id]+1||self.store.members.contains_key(id){
            return Err(format!("invalid or unavailable pool slot {id}"))
        }
        let mut member=self.plan.member(id,driver,h.generation)?;
        for (key,v) in c["components"].as_object().ok_or("expected spawn overrides")?{
            let schema=self.plan.config.components.get(key).ok_or_else(||format!("missing component {key}"))?;
            if !member.components.contains_key(key){return Err(format!("{pool}: {key} is not a prefab component"))}
            member.components.insert(key.clone(),schema.value(&format!("{id}.{key}"),v)?);
        }
        self.creators.insert(id.into(),owner.into());
        self.store.generations.insert(id.into(),h.generation);
        self.store.members.insert(id.into(),member);
        let pose=self.plan.base[id].clone();
        let mut change=c["value"].clone();
        let overrides=change.as_object_mut().ok_or("invalid spawn change")?;
        if let Some(mass)=self.plan.base_mass.get(id) {
            self.game.physics.apply(id,crate::BodyAction::MassProperties(*mass))?;
        }
        if let Some(body)=self.game.physics.body(id){
            if body.kind==BodyKind::Dynamic{
                overrides.entry("velocity").or_insert(json!(body.velocity));
                overrides.entry("angularVelocity").or_insert(json!(body.angular_velocity));
            }
            overrides.insert("enabled".into(),json!(true));
            overrides.entry("translation").or_insert(json!(pose.translation));
        }
        overrides.insert("snap".into(),json!(true));
        self.game.poses.insert(id.into(),pose);
        self.change("world",id,&change,None)?;
        self.log("entity.spawn",json!({"owner":owner,"handle":h,"prefab":pool}))
    }
fn message(&mut self,owner:&str,c:&Value,broadcast:bool)->Result<()>{
        let name=key(c)?;
        let schema=self.plan.config.events.get(name).ok_or_else(||format!("unknown event {name}"))?;
        if self.module(owner).is_some_and(|m|!m.publish.contains(name)){return Err(format!("publish {name} not declared"))}
        let data=schema.value(name,&c["data"])?;
        if data.to_string().len()>4096{return Err("message payload exceeds 4096 bytes".into())}
        let addresses=if broadcast{
            let mut list=self.plan.subscribers.get(name).cloned().unwrap_or_default();
            list.retain(|a|self.store.instance(a).is_some_and(|b|b.enabled));
            list.push("world".into());list
        }else if c["target"].is_null(){vec!["world".into()]}else{
            let h=target(c)?;let member=self.store.resolve(&h)?;
            if self.creators.get(&h.id).is_some_and(|creator|creator!=owner){
                return Err(format!("only the creating owner can address provisional {}",h.id))
            }
            let binding=c["binding"].as_str().unwrap_or("");
            let list=member.bindings.iter().filter(|(k,b)|b.enabled&&(binding.is_empty()||binding==*k)&&self.plan.config.behaviors[&b.module].subscribe.contains(name))
                .map(|(k,_)|format!("{}/{k}",h.id)).collect::<Vec<_>>();
            if list.is_empty(){return Err(format!("missing_subscriber {} for {name}",h.id))}
            list
        };
        let sender=owner.split_once('/').map(|(id,_)|self.store.members[id].handle.clone());
        for address in addresses{
            if self.store.queue.len()>=512{return Err("message delivery budget exceeded".into())}
            self.store.serial=self.store.serial.checked_add(1).ok_or("message counter exhausted")?;
            let packet=Envelope{tick:self.tick,sequence:self.store.serial,source:owner.into(),sender:sender.clone(),target:address,name:name.into(),data:data.clone()};
            self.log("message.sent",json!({"to":packet.target,"from":owner,"name":name,"sequence":packet.sequence}))?;
            self.store.queue.push(packet)
        }
        Ok(())
    }
    fn timer(&mut self,owner:&str,c:&Value,cancel:bool)->Result<()>{
        let name=key(c)?;
        let slot=format!("{owner}/{name}");
        if cancel{
            let removed=self.store.timers.remove(&slot).is_some();
            self.log("timer.cancelled",json!({"owner":owner,"key":name,"removed":removed}))
        }else{
            let delay=value::<u32>(&c["delay"])?.max(1);let interval=value::<u32>(&c["interval"])?;
            if delay>crate::MAX_TICKS||interval>crate::MAX_TICKS||c["data"].to_string().len()>2048{return Err("timer outside allowed duration or data size".into())}
            self.store.timers.insert(slot,Timer{owner:owner.into(),key:name.into(),due:self.tick+delay,interval,data:c["data"].clone()});
            if self.store.timers.len()>1024{return Err("too many live timers".into())}
            Ok(())
        }
    }
fn query(&mut self,owner:&str,c:&Value)->Result<()>{
        self.queries+=1;
        if self.queries>64{return Err("at most 64 SDK queries per tick".into())}
        let key=key(c)?;
        let query=&c["value"];
        let coord=|key:&str|->Result<[f32;2]>{
            let p:[f32;2]=value(&query[key])?;
            if !p.iter().all(|v|v.is_finite()&&v.abs()<=10000.){return Err("invalid query point".into())}
            Ok(p)
        };
        let result=match query["type"].as_str(){
            Some("transition")=>{
                self.allow(owner,"Level")?;
                if !self.out["level"].is_null(){return Err("conflicting level transition requests".into())}
                self.out["level"]=query["value"].clone();
                if !self.out["level"].is_object(){return Err("transition requires a level request in value".into())}
                json!({"requested":true})
            }
            Some("extension")=>{
                let crate::plugins::simulation::script::Request::Extension{plugin,method,args}=value(query)?;
                if self.module(owner).is_some_and(|m|!m.plugins.contains(&plugin)){
                    return Err(format!("undeclared plugin {plugin}"))
                }
                self.game.run_method(self.stage,self.tick,self.seed,&mut self.extensions,&plugin,&method,&args)?.0
            },
            Some("plugin")=>{
                let mut payload=query.clone();
                payload.as_object_mut().ok_or("plugin request must be an object")?.remove("type");
                let request:crate::plugins::Request=value(&payload)?;
                if self.module(owner).is_some_and(|m|!m.plugins.contains(&request.plugin)){
                    return Err(format!("undeclared plugin {}",request.plugin))
                }
                json!(self.plugins.call(self.stage,self.tick,self.seed,&request)?)
            },
            Some("route"|"routeCheck")=>self.game.request_navigation(self.stage,self.tick,query)?,
            Some("spots")=>{
                let members=&self.store.members;
                let generation=|id:&str|members.get(id).map(|m|m.handle.generation);
                let ctx=crate::npc::SpotsContext{
                    world:&self.stage.world_id,
                    physics:&self.game.physics,
                    terrain:&self.stage.terrain,
                    poses:&self.game.poses,
                    tags:&self.stage.actor_tags,
                    plan:self.stage.npc.as_ref(),
                    storage:self.game.npc.as_ref(),
                    mesh:self.game.walk_mesh(self.stage),
                    generation:&generation,
                };
                let report=crate::npc::spots::evaluate(&ctx,query)?;
                self.visits+=report["rays"].as_u64().unwrap_or(0) as usize;
                report
            },
            Some("water")=>self.water.sample(self.stage,&self.game.physics,self.tick,query,self.game.water_provider(self.stage,self.tick.saturating_sub(1),self.seed,&self.providers))?,
            Some("terrain")=>{
                let [x,z]=coord("point")?;let t=&self.stage.terrain;
                let provider=self.game.water_provider(self.stage,self.tick.saturating_sub(1),self.seed,&self.providers);
                let height=if provider.is_some()||t.hydrology.is_some(){
                    let (water,time)=self.water.field(self.stage,&self.game.physics,self.tick);
                    water.resolve(glam::vec3(x,self.stage.water_y,z),time,None,provider)?.map(|s|s.height)
                }else{Some(self.stage.water_y)};
                json!({"height":t.height(x,z),"normal":t.normal(x,z).to_array(),"road":t.road(x,z),"water":height})
            }
            Some("path"|"sight"|"reachable")=>{
                let [x,z]=coord("from")?;let [u,v]=coord("to")?;
                let a=Pos::metres(x,z);let b=Pos::metres(u,v);
                let r=query["radius"].as_f64().unwrap_or(0.3);
                if !a.inside()||!b.inside()||!(0.0..=10.).contains(&r){return Err("invalid navigation query".into())}
                if query["type"]=="sight"{json!({"visible":self.nav.sight(a,b,query["except"].as_str().unwrap_or(""))})}
                else{
                    self.visits+=4096;
                    if self.visits>16384{return Err("navigation budget exceeded".into())}
                    let path=self.nav.path(a,b,(r*100.).round()as i32);
                    let points=if query["type"]=="path"{path.iter().flatten().take(128).map(|p|p.xy()).collect::<Vec<_>>()}else{vec![]};
                    json!({"reachable":path.is_some(),"points":points,"truncated":path.is_some_and(|p|p.len()>128)})
                }
            },
            _=>{
                let q:PhysicsQuery=value(query)?;
                let hits=self.cache.cast(&self.game.physics,&self.stage.terrain,&q)?;
                self.visits+=hits.len();
                json!(hits)
            }
        };
        let map=self.results.entry(owner.into()).or_insert_with(||json!({}));
        if map.get(key).is_some(){return Err(format!("duplicate query {owner}/{key}"))}
        map[key]=result;
        Ok(())
    }
    fn command(&mut self,owner:&str,c:&Value)->Result<()>{
        self.commands+=1;
        if self.commands>2048{return Err("too many SDK commands".into())}
        let op=c["op"].as_str().ok_or("expected intent")?;
        match op{
            "spawn"=>self.spawn(owner,c),
            "schedule"|"cancel"=>self.timer(owner,c,op=="cancel"),
            "emit"|"send"=>self.message(owner,c,op=="emit"),
            "request"=>self.query(owner,c),
            "npc"=>{self.allow(owner,"Npc")?;crate::npc::append_sdk(owner,c,self.out)},
            "sound"|"event"=>{
                let field=if op=="sound"{"sounds"}else{"events"};
                if self.out.get(field).is_none(){self.out[field]=json!([])}
                self.out[field].as_array_mut().ok_or("events and sounds must be arrays")?.push(c["value"].clone());Ok(())
            },
            "joint"=>{
                self.allow(owner,"Body")?;
                let id=c["key"].as_str().ok_or("expected a joint id")?;
                self.reserve(id,"joint")?;
                if self.out.get("joints").is_none(){self.out["joints"]=json!({})}
                self.out["joints"][id]=c["value"].clone();Ok(())
            },
            "finish"=>{
                if !self.out["finish"].is_null(){return Err("multiple finish intents".into())}
                self.out["finish"]=c["value"].clone();Ok(())
            },
            _=>{
                let h=target(c)?;self.store.resolve(&h)?;
                if self.creators.get(&h.id).is_some_and(|creator|creator!=owner){
                    return Err(format!("only the creating owner can address provisional {}",h.id))
                }
                let id=&h.id;
                self.controls(owner,id)?;
                match op{
                    "extensionWrite"=>{
                        let plugin=c["plugin"].as_str().ok_or("missing plugin name")?;
                        let component=c["component"].as_str().ok_or("missing component name")?;
                        if self.module(owner).is_some_and(|m|!m.plugins.contains(plugin)){
                            return Err(format!("undeclared plugin {plugin}"))
                        }
                        let patch=&c["value"];
                        for key in patch.as_object().ok_or("expected component fields")?.keys(){
                            self.reserve(id,&format!("Extensions/{plugin}/{component}/{key}"))?;
                        }
                        self.game.extensions.patch(self.stage,plugin,id,component,patch)
                    },
                    "change"=>self.change(owner,id,&c["value"],None),
                    "write"|"add"|"remove"=>self.component(owner,id,op,c),
                    "destroy"=>{self.retire.insert(id.clone());Ok(())},
                    "enable"=>{
                        let k=key(c)?;
                        self.reserve(id,&format!("binding:{k}"))?;
                        let b=self.store.members.get_mut(id).unwrap().bindings.get_mut(k).ok_or("no such binding")?;
                        b.enabled=value(&c["value"])?;Ok(())
                    }
                    _=>Err(format!("unknown SDK effect {op}"))
                }
            }
        }
    }
fn update(&mut self,r:&Row,reload:bool)->Result<()>{
        if r.streams.len()>32||!r.streams.keys().all(|k|valid_id(k)){return Err("invalid stream name or count".into())}
        if r.owner=="world"{
            if !r.state.is_object(){return Err("world state must be an object".into())}
            let state=if let Some(schema)=&self.plan.config.state_schema{schema.value("state",&r.state)?}else{r.state.clone()};
            self.out["state"]=state;
            self.store.streams=r.streams.clone();
            self.store.version=self.plan.config.version;
        }else{
            let inst=self.store.instance_mut(&r.owner).ok_or("binding vanished")?;
            let spec=&self.plan.config.behaviors[&inst.module];
            inst.state=spec.state.value(&format!("{}.state",r.owner),&r.state)?;
            if inst.state.to_string().len()>16384{return Err("binding state exceeds 16 KiB".into())}
            inst.streams=r.streams.clone();inst.version=spec.version;
            if !reload{inst.started=true;inst.active=inst.enabled;}
        }
        Ok(())
    }
    fn rejected(&self,profile:&mut Profiler,owner:&str,command:Option<(usize,&Value)>){
        if !profile.capture{return}
        let module=self.store.instance(owner).map_or("world",|b|b.module.as_str());
        let script=self.module(owner).map_or(self.plan.game_script.as_str(),|b|b.script.as_str());
        profile.reject_proposal(module,script,owner,command);
    }
    pub fn apply(&mut self,rows:Vec<Row>,reload:bool,profile:&mut Profiler)->Result<()>{
        // All handler snapshots are from the same barrier. No effect can alter
        // the state seen by a later handler or its activation flags this tick.
        for row in &rows{
            if let Err(err)=self.update(row,reload){
                self.rejected(profile,&row.owner,None);
                return Err(err)
            }
        }
        for row in rows{
            if reload&&!row.commands.is_empty(){return Err(format!("{}: reload migration must be pure",row.owner))}
            for (i,cmd) in row.commands.iter().enumerate(){
                if let Err(err)=self.command(&row.owner,cmd){
                    self.rejected(profile,&row.owner,Some((i,cmd)));
                    return Err(format!("{} command {i} {}: {err}",row.owner,cmd["op"]))
                }
            }
        }
        if self.creators.len()+self.retire.len()>64{return Err("at most 64 entity lifetime transitions per tick".into())}
        for id in std::mem::take(&mut self.retire){
            let member=self.store.members.remove(&id).ok_or("retired before destroy")?;
            let prefix=format!("{id}/");
            self.store.timers.retain(|_,t|!t.owner.starts_with(&prefix));
            self.store.queue.retain(|msg|!msg.target.starts_with(&prefix));
            self.results.retain(|owner,_|!owner.starts_with(&prefix));
            let mut gone=json!({"visible":false,"snap":true});
            if self.game.physics.body(&id).is_some(){gone["enabled"]=json!(false)}
            self.out["actors"][&id]=gone;
            self.log("entity.destroy",json!({"handle":member.handle}))?
        }
        if !reload{self.store.results=std::mem::take(&mut self.results);}
        if serde_json::to_vec(&self.store).map_err(|e|e.to_string())?.len()>1_048_576{return Err("persistent SDK state exceeds 1 MiB".into())}
        Ok(())
    }
}
