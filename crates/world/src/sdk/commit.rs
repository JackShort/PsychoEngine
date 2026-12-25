//! Resolve ownership and shape before publishing a tick. The enclosing staging
//! transaction is discarded in full on any error.
use super::*;
use crate::{Pos,BodyKind,physics::PhysicsQuery};
use dispatch::{Command,Returned,lap};
use schema::Path;
fn target(c:&Value)->Result<Handle>{
    serde_json::from_value(c["target"].clone()).map_err(|_|"expected a typed entity reference".into())
}
fn key(c:&Value)->Result<&str>{
    c["key"].as_str().filter(|k|valid_id(k)).ok_or_else(||"expected a stable key".into())
}
fn value<T:serde::de::DeserializeOwned>(v:&Value)->Result<T>{
    serde_json::from_value(v.clone()).map_err(|e|e.to_string())
}
/// Check the state that a behavior returned and fill in what it left out.
pub(super) fn check_state(plan:&Plan,stage:&Stage,module:&str,row:&mut Returned)->Result<()>{
    if row.checked{return Ok(())}
    let path=Path::Root(&row.owner);
    row.state=plan.config.behaviors[module].state.take(Path::Field(&path,"state"),row.state.take())?;
    if !stage.budgets.simulation.is_unconstrained(){
        let kib=16usize.saturating_mul(stage.budgets.simulation.vm_scale() as usize);
        if crate::json_longer(&row.state,kib.saturating_mul(1024)){return Err(format!("binding state exceeds {kib} KiB"))}
    }
    row.checked=true;
    Ok(())
}
/// The component that a field of an actor belongs to.
fn component_of(field:&str)->Option<&'static str>{
    Some(match field{
        "translation"|"rotation"|"scale"|"snap"=>"Transform",
        "clip"|"seconds"|"animation"=>"Animation",
        "visible"|"opacity"|"tint"|"emission"|"roughness"|"metallic"|"wetness"|"wetnessDirect"|"layerBlend"|"layerBlendOffset"|"materials"=>"Visual",
        "light"=>"Light","emitter"=>"Emitter",
        "enabled"|"velocity"|"angularVelocity"|"impulse"|"force"|"torque"|"actions"|"navigate"|"mass"|"inertia"|"inertiaOrientation"|"centerOfMass"|"massProperties"=>"Body",
        _=>return None,
    })
}
/// Whether an owner may change an actor that it did not make in this tick.
fn controls(plan:&Plan,stage:&Stage,owner:&str,id:&str)->bool{
    if owner=="world"{return true}
    let Some((me,k))=owner.split_once('/')else{return false};
    id==me||stage.actors[me].bindings[k].controls.contains(id)
        ||(plan.config.uses_scene_graph()&&stage.hierarchy.is_descendant_of(id,me))
}
/// Check the commands that only set fields of an actor, on the thread that made the call. What
/// they are checked against is the same for all calls of a tick. The others stay as they are, and
/// so does one that must be refused.
pub(super) fn prepare(store:&Storage,plan:&Plan,stage:&Stage,module:&str,row:&mut Returned){
    let spec=plan.config.behaviors.get(module);
    let may=|component:&str|spec.is_none_or(|m|m.write.contains(component));
    for command in &mut row.commands{
        let Command::Other(c)=command else{continue};
        let write=match c["op"].as_str(){Some("change")=>false,Some("write")=>true,_=>continue};
        let Some(h)=Ref::of(&c["target"])else{continue};
        let Some(fields)=c["value"].as_object()else{continue};
        let allowed=if write{
            c["key"].as_str().is_some_and(|k|BUILTINS.contains(&k)&&!matches!(k,"Light"|"Emitter")&&may(k)&&fields.keys().all(|f|component_of(f)==Some(k)))
        }else{fields.keys().all(|f|component_of(f).is_some_and(may))};
        if !allowed||store.find(h).is_err()||!controls(plan,stage,&row.owner,h.id){continue}
        if let (Value::String(id),Value::Object(fields))=(c["target"]["id"].take(),c["value"].take()){*command=Command::Set{write,id,fields};}
    }
}
pub(super) fn destroyed(store:&Storage,stage:&Stage,rows:&[Returned])->Result<Set<String>>{
    let mut retired=Set::new();
    let mut active=Set::new();
    // Gather finalizers only for generations present at the read barrier.
    // A birth followed by retirement consumes its generation, but never
    // enters a committed view. Its handlers must not run.
    for row in rows {
        let mut provisional=Set::new();
        for c in &row.commands {
            let Command::Other(c)=c else{continue};
            match c["op"].as_str(){
                Some("spawn")=>{provisional.insert(target(c)?);}
                Some("destroy")=>{
                    let h=target(c)?;
                    if !retired.insert(h.clone()){return Err("duplicate retirement".into())}
                    if !provisional.contains(&h){
                        store.resolve(&h)?;
                        if stage.hierarchy.enabled{
                            for (cid,_) in stage.hierarchy.descendants(&h.id,None){
                                if store.members.contains_key(&cid){active.insert(cid);}
                            }
                        }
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
    step:&'a mut Step,tick:u32,out:&'a mut Value,
    /// What has a writer in this tick, except the fields of an actor. Those stand in `out`.
    writes:Set<(String,String)>,retire:Set<String>,
    seed:u32,
    cache:crate::physics::FrameQueries,poses:crate::physics::animated::PoseCache,
    creators:Map<String,String>,root_births:usize,root_retires:usize,queries:usize,visits:usize,commands:usize,results:Map<String,Value>,
}
impl<'a> Changeset<'a>{
    pub(super) fn new(store:&'a mut Storage,game:&'a mut Arcade,nav:&'a Navigation,plan:&'a Plan,stage:&'a Stage,step:&'a mut Step,tick:u32,seed:u32,out:&'a mut Value,scene:scene::Reservation)->Result<Self>{
        if !out.is_object(){return Err("world step must return an object".into())}
        if let Some(actors)=out.get("actors"){
            for (id,change) in actors.as_object().ok_or("actors must be a map")?{
                if !store.members.contains_key(id)||stage.actors[id].pool.is_some(){return Err(format!("{id}: pooled actors require live handles"))}
                if !change.is_object(){return Err("actor intent must be an object".into())}
            }
        }else{out["actors"]=json!({});}
        Ok(Self{seed,store,game,nav,plan,stage,step,tick,out,writes:Set::new(),retire:Set::new(),cache:scene.cache,poses:Default::default(),creators:Map::new(),root_births:0,root_retires:0,queries:scene.queries,visits:0,commands:0,results:Map::new()})
    }
    fn unconstrained(&self)->bool{
        self.stage.budgets.simulation.is_unconstrained()
    }
    fn cap(&self,web_limit:usize)->usize{
        if self.unconstrained(){
            crate::budgets::SAFE_MAX_COUNT
        }else{
            web_limit.saturating_mul(self.stage.budgets.simulation.vm_scale() as usize)
        }
    }
    fn log(&mut self,kind:&str,detail:Value)->Result<()>{
        if self.step.events.len()>=self.cap(512){return Err("SDK event budget exceeded".into())}
        self.step.events.push(Event::new(self.tick,kind,&detail.to_string()));Ok(())
    }
    fn module(&self,owner:&str)->Option<&'a Behavior>{
        self.store.instance(owner).and_then(|inst|self.plan.config.behaviors.get(&inst.module))
    }
    fn controls(&self,owner:&str,id:&str)->Result<()>{
        if self.creators.get(id).is_some_and(|name|name==owner)||controls(self.plan,self.stage,owner,id){return Ok(())}
        Err(format!("no control over {id}"))
    }
    fn allow(&self,owner:&str,k:&str)->Result<()>{Self::may(self.module(owner),k)}
    /// Nothing stands for the world, which may write everything.
    fn may(spec:Option<&Behavior>,k:&str)->Result<()>{
        if spec.is_some_and(|m|!m.write.contains(k)){return Err(format!("missing write capability for {k}"))}
        Ok(())
    }
    /// Set fields of an actor that nobody has set in this tick.
    fn set(&mut self,id:String,fields:serde_json::Map<String,Value>)->Result<()>{
        use serde_json::map::Entry;
        if fields.is_empty(){return Ok(())}
        match self.out["actors"].as_object_mut().ok_or("actors must be a map")?.entry(id){
            Entry::Vacant(new)=>{new.insert(Value::Object(fields));}
            Entry::Occupied(mut old)=>for (field,v) in fields{
                if old.get().get(&field).is_some(){return Err(format!("conflicting_write {}.{field}",old.key()))}
                old.get_mut()[field]=v;
            }
        }
        Ok(())
    }
    fn reserve(&mut self,id:&str,field:&str)->Result<()>{
        if !self.writes.insert((id.into(),field.into())){return Err(format!("conflicting_write {id}.{field}"))}
        Ok(())
    }
    fn change(&mut self,spec:Option<&Behavior>,id:&str,v:Value,required:Option<&str>)->Result<()>{
        let Value::Object(fields)=v else{return Err("change expects an object".into())};
        for(k,val) in fields{
            let component=component_of(&k).ok_or_else(||format!("unknown property {k}"))?;
            if required.is_some_and(|r|r!=component){return Err(format!("{component}.{k} cannot be set via {required:?}"))}
            Self::may(spec,component)?;
            self.set(id.into(),[(k,val)].into_iter().collect())?;
        }
        Ok(())
    }
    fn component(&mut self,spec:Option<&Behavior>,id:&str,op:&str,c:&mut Value)->Result<()>{
        let value=c["value"].take();
        let k=key(c)?;
        Self::may(spec,k)?;
        if BUILTINS.contains(&k){
            if op!="write"{return Err("runtime add/remove is limited to declared data components".into())}
            if matches!(k,"Light"|"Emitter"){
                let name=k.to_ascii_lowercase();
                if !value.is_object(){return Err(format!("{k} patch must be an object"))}
                return self.set(id.into(),[(name,value)].into_iter().collect())
            }
            return self.change(spec,id,value,Some(k))
        }
        self.reserve(id,&format!("data:{k}"))?;
        let schema=self.plan.config.components.get(k).ok_or_else(||format!("unknown component {k}"))?;
        let data=&mut self.store.members.get_mut(id).ok_or("missing component target")?.components;
        if (op=="add")==data.contains_key(k){return Err(format!("{id}.{k} cannot {op} in its current state"))}
        if op=="remove"{data.remove(k);}else{
            let v=if op=="write"&&schema.kind=="object"{
                let mut merged=data[k].clone();
                let Value::Object(patch)=value else{return Err("object patch required".into())};
                for(field,v)in patch{merged[field]=v;}
                merged
            }else{value};
            data.insert(k.into(),schema.take(Path::Field(&Path::Root(id),k),v)?);
        }
        Ok(())
    }
    fn apply_node_spawn_override(&self,child_id:&str,member:&mut Member,patch:&Value,change:&mut serde_json::Map<String,Value>)->Result<()>{
        let obj=patch.as_object().ok_or("node spawn override must be an object")?;
        for (k,v) in obj{
            if let Some(schema)=self.plan.config.components.get(k){
                if !member.components.contains_key(k){return Err(format!("{child_id}: {k} is not a prefab component"))}
                member.components.insert(k.clone(),schema.value(&format!("{child_id}.{k}"),v)?);
                continue;
            }
            match k.as_str(){
                "Transform"=>{
                    let tr=v.as_object().ok_or("Transform override must be an object")?;
                    for (tk,tv) in tr{
                        match tk.as_str(){
                            "translation"|"rotation"|"scale"=>{change.insert(tk.clone(),tv.clone());}
                            "at"=>{change.insert("translation".into(),tv.clone());}
                            _=>return Err(format!("{child_id}: unknown Transform override field {tk}")),
                        }
                    }
                }
                "at"=>{change.insert("translation".into(),v.clone());}
                "translation"|"rotation"|"scale"|"visible"|"opacity"|"tint"|"emission"|"roughness"|"metallic"|"wetness"|"wetnessDirect"|"layerBlend"|"layerBlendOffset"|"materials"|"clip"|"seconds"=>{
                    change.insert(k.clone(),v.clone());
                }
                "Visual"|"Body"|"Animation"=>{
                    let inner=v.as_object().ok_or_else(||format!("{k} override must be an object"))?;
                    for (fk,fv) in inner{change.insert(fk.clone(),fv.clone());}
                }
                "Light"=>{change.insert("light".into(),v.clone());}
                "Emitter"=>{change.insert("emitter".into(),v.clone());}
                _=>return Err(format!("{child_id}: unknown spawn override component {k}")),
            }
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
        let mut child_overrides=Map::<String,Value>::new();
        let node_keys=self.plan.node_keys.get(id);
        for (key,v) in c["components"].as_object().ok_or("expected spawn overrides")?{
            if let Some(schema)=self.plan.config.components.get(key){
                if !member.components.contains_key(key){return Err(format!("{pool}: {key} is not a prefab component"))}
                member.components.insert(key.clone(),schema.value(&format!("{id}.{key}"),v)?);
            }else if let Some(cid)=node_keys.and_then(|m|m.get(key)){
                child_overrides.insert(cid.clone(),v.clone());
            }else{
                return Err(format!("missing component {key}"))
            }
        }
        self.root_births+=1;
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
        self.change(None,id,change,None)?;
        let mut child_handles=vec![];
        if let Some(subtree)=self.plan.pool_subtrees.get(id).cloned(){
            for cid in subtree{
                let child_driver=self.stage.actors.get(&cid).ok_or("unknown pooled subtree child")?;
                let child_gen=self.store.generations.get(&cid).copied().unwrap_or(0).checked_add(1).ok_or("generation exhausted")?;
                let mut child_member=self.plan.member(&cid,child_driver,child_gen)?;
                let mut child_change=serde_json::Map::new();
                if let Some(patch)=child_overrides.get(&cid){
                    self.apply_node_spawn_override(&cid,&mut child_member,patch,&mut child_change)?;
                }
                let child_handle=child_member.handle.clone();
                self.creators.insert(cid.clone(),owner.into());
                self.store.generations.insert(cid.clone(),child_gen);
                self.store.members.insert(cid.clone(),child_member);
                if let Some(local)=self.plan.base_locals.get(&cid){
                    self.game.locals.insert(cid.clone(),local.clone());
                }
                let base_pose=self.plan.base[&cid].clone();
                if let Some(mass)=self.plan.base_mass.get(&cid){
                    self.game.physics.apply(&cid,crate::BodyAction::MassProperties(*mass))?;
                }
                if let Some(body)=self.game.physics.body(&cid){
                    if body.kind==BodyKind::Dynamic{
                        child_change.entry("velocity").or_insert(json!(body.velocity));
                        child_change.entry("angularVelocity").or_insert(json!(body.angular_velocity));
                    }
                    child_change.insert("enabled".into(),json!(true));
                }
                child_change.entry("visible").or_insert(json!(base_pose.visible));
                child_change.insert("snap".into(),json!(true));
                self.game.poses.insert(cid.clone(),base_pose);
                self.change(None,&cid,Value::Object(child_change),None)?;
                child_handles.push(child_handle);
            }
        }
        if child_handles.is_empty(){
            self.log("entity.spawn",json!({"owner":owner,"handle":h,"prefab":pool}))
        }else{
            self.log("entity.spawn",json!({"owner":owner,"handle":h,"prefab":pool,"children":child_handles}))
        }
    }
    fn hierarchy_message(&mut self,owner:&str,c:&Value,down:bool)->Result<()>{
        if !self.plan.config.uses_scene_graph(){
            return Err("scene_graph_disabled: enable play.sdk.sceneGraph or sdk.version >= 2".into());
        }
        let name=key(c)?;
        let schema=self.plan.config.events.get(name).ok_or_else(||format!("unknown event {name}"))?;
        if self.module(owner).is_some_and(|m|!m.publish.contains(name)){return Err(format!("publish {name} not declared"))}
        let data=schema.value(name,&c["data"])?;
        let payload_limit=self.cap(4096);
        if data.to_string().len()>payload_limit{return Err(format!("message payload exceeds {payload_limit} bytes"))}
        let h=target(c)?;
        self.store.resolve(&h)?;
        if self.creators.get(&h.id).is_some_and(|creator|creator!=owner){
            return Err(format!("only the creating owner can address provisional {}",h.id))
        }
        let max_depth=match c.get("maxDepth"){
            None|Some(Value::Null)=>None,
            Some(v)=>{
                let d=v.as_u64().ok_or("maxDepth must be an integer 1..32")? as usize;
                if !(1..=32).contains(&d){return Err("maxDepth must be 1..32".into())}
                Some(d)
            }
        };
        let tags:Vec<String>=match c.get("tags"){
            None|Some(Value::Null)=>vec![],
            Some(v)=>{
                let list:Vec<String>=value(v)?;
                if list.len()>32||list.iter().any(|t|t.is_empty()||t.len()>96){return Err("tags filter accepts up to 32 nonempty tag strings".into())}
                list
            }
        };
        let entities:Vec<String>=if down{
            self.stage.hierarchy.descendants(&h.id,max_depth).into_iter().map(|(id,_)|id).collect()
        }else{
            let mut anc=self.stage.hierarchy.ancestors(&h.id);
            if let Some(limit)=max_depth{anc.truncate(limit);}
            anc
        };
        let mut addresses=Vec::new();
        for eid in entities{
            let Some(member)=self.store.members.get(&eid) else {continue};
            if !tags.is_empty(){
                let etags=self.plan.tags.get(&eid).map(Vec::as_slice).unwrap_or(&[]);
                if !tags.iter().any(|t|etags.contains(t)){continue}
            }
            for (k,b) in &member.bindings{
                if b.enabled&&self.plan.config.behaviors[&b.module].subscribe.contains(name){
                    addresses.push(format!("{eid}/{k}"));
                }
            }
        }
        let sender=owner.split_once('/').map(|(id,_)|self.store.members[id].handle.clone());
        let scope=if down{"down"}else{"up"};
        let queue_limit=self.cap(512);
        for address in addresses{
            if self.store.queue.len()>=queue_limit{return Err("message delivery budget exceeded".into())}
            self.store.serial=self.store.serial.checked_add(1).ok_or("message counter exhausted")?;
            let packet=Envelope{tick:self.tick,sequence:self.store.serial,source:owner.into(),sender:sender.clone(),target:address,name:name.into(),data:data.clone()};
            self.log("message.sent",json!({"to":packet.target,"from":owner,"name":name,"sequence":packet.sequence,"scope":scope}))?;
            self.store.queue.push(packet);
        }
        Ok(())
    }
fn message(&mut self,owner:&str,c:&Value,broadcast:bool)->Result<()>{
        let name=key(c)?;
        let schema=self.plan.config.events.get(name).ok_or_else(||format!("unknown event {name}"))?;
        if self.module(owner).is_some_and(|m|!m.publish.contains(name)){return Err(format!("publish {name} not declared"))}
        let data=schema.value(name,&c["data"])?;
        let payload_limit=self.cap(4096);
        if data.to_string().len()>payload_limit{return Err(format!("message payload exceeds {payload_limit} bytes"))}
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
        let queue_limit=self.cap(512);
        for address in addresses{
            if self.store.queue.len()>=queue_limit{return Err("message delivery budget exceeded".into())}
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
            let data_limit=self.cap(2048);
            if delay>crate::MAX_PLAY_TICKS||interval>crate::MAX_PLAY_TICKS||c["data"].to_string().len()>data_limit{return Err("timer outside allowed duration or data size".into())}
            self.store.timers.insert(slot,Timer{owner:owner.into(),key:name.into(),due:self.tick+delay,interval,data:c["data"].clone()});
            if self.store.timers.len()>self.cap(1024){return Err("too many live timers".into())}
            Ok(())
        }
    }
fn query(&mut self,owner:&str,c:&Value)->Result<()>{
        self.queries+=1;
        let query_limit=self.cap(64);
        if self.queries>query_limit{return Err(format!("at most {query_limit} SDK queries per tick"))}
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
            Some("nativePlugin")=>{
                fn default_args()->Value{json!({})}
                #[derive(Deserialize)]
                #[serde(tag="type",rename_all="camelCase",deny_unknown_fields)]
                enum NativeCmd{
                    NativePlugin{
                        plugin:String,
                        method:String,
                        #[serde(default="default_args")]
                        args:Value,
                    }
                }
                let NativeCmd::NativePlugin{plugin,method,args}=value(query)?;
                if self.module(owner).is_some_and(|m|!m.plugins.contains(&plugin)){
                    return Err(format!("undeclared plugin {plugin}"))
                }
                self.game.run_native_command(self.stage,self.tick,self.seed,&plugin,&method,&args)?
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
            Some("water")=>crate::plugin::services::query_water_request(self.stage,self.tick,query,self.game.native_water_field(self.stage))?,
            Some("terrain")=>{
                let [x,z]=coord("point")?;let t=&self.stage.terrain;
                let water_y=self.stage.water_y;
                let native=self.game.native_water_field(self.stage);
                let height=if let Some(field)=native{
                    let seconds=self.tick.saturating_sub(1) as f32 / crate::HZ as f32;
                    let p=glam::vec3(x,water_y,z);
                    match field.sample(p,seconds){
                        Some(s)=>{crate::plugin::services::validate_water_sample(&s)?;Some(s.height)}
                        None=>None,
                    }
                }else{Some(water_y)};
                let mut v=json!({"height":t.height(x,z),"normal":t.normal(x,z).to_array(),"road":t.road(x,z),"water":height});
                t.describe(x,z,&mut v);
                v
            }
            Some("path"|"sight"|"reachable")=>{
                let [x,z]=coord("from")?;let [u,v]=coord("to")?;
                let a=Pos::metres(x,z);let b=Pos::metres(u,v);
                let r=query["radius"].as_f64().unwrap_or(0.3);
                if !a.inside()||!b.inside()||!(0.0..=10.).contains(&r){return Err("invalid navigation query".into())}
                if query["type"]=="sight"{json!({"visible":self.nav.sight(a,b,query["except"].as_str().unwrap_or(""))})}
                else{
                    self.visits+=4096;
                    if self.visits>self.cap(16384){return Err("navigation budget exceeded".into())}
                    let path=self.nav.path(a,b,(r*100.).round()as i32);
                    let points=if query["type"]=="path"{path.iter().flatten().take(4096).map(|p|p.xy()).collect::<Vec<_>>()}else{vec![]};
                    json!({"reachable":path.is_some(),"points":points,"truncated":path.is_some_and(|p|p.len()>4096)})
                }
            },
            Some("bone"|"hitRegions")=>{
                #[derive(Deserialize)]
                #[serde(tag="type",rename_all="camelCase",deny_unknown_fields)]
                enum PoseQuery{
                    Bone{actor:String,bone:String},
                    HitRegions{actor:String},
                }
                let pose_tick=self.tick.saturating_sub(1);
                match value::<PoseQuery>(query)?{
                    PoseQuery::Bone{actor,bone}=>{
                        let sample=crate::physics::animated::query_bone(self.stage,&self.game.physics,&self.game.poses,pose_tick,&self.poses,&actor,&bone)?;
                        json!(sample)
                    }
                    PoseQuery::HitRegions{actor}=>{
                        let regions=crate::physics::animated::query_hit_regions(self.stage,&self.game.physics,&self.game.poses,pose_tick,&self.poses,&actor)?;
                        self.visits+=regions.len();
                        json!(regions)
                    }
                }
            }
            _=>{
                let q:PhysicsQuery=value(query)?;
                let hits=crate::physics::animated::query_physics_at(self.stage,&self.game.physics,&self.game.poses,Some(&self.game.previous),self.tick.saturating_sub(1),&self.cache,&self.poses,&q)?;
                self.visits+=hits.len();
                json!(hits)
            }
        };
        let map=self.results.entry(owner.into()).or_insert_with(||json!({}));
        if map.get(key).is_some(){return Err(format!("duplicate query {owner}/{key}"))}
        map[key]=result;
        Ok(())
    }
    /// Takes from the command what goes into the output.
    fn command(&mut self,owner:&str,c:&mut Command)->Result<()>{
        self.commands+=1;
        if self.commands>self.cap(2048){return Err("too many SDK commands".into())}
        let c=match c{
            Command::Set{id,fields,..}=>return self.set(std::mem::take(id),std::mem::take(fields)),
            Command::Other(c)=>c,
        };
        let op=c["op"].as_str().ok_or("expected intent")?;
        if matches!(op,"change"|"write"|"add"|"remove"|"destroy"|"enable"){return self.effect(owner,c)}
        match op{
            "spawn"=>self.spawn(owner,c),
            "schedule"|"cancel"=>self.timer(owner,c,op=="cancel"),
            "emit"|"send"=>self.message(owner,c,op=="emit"),
            "sendUp"|"sendDown"=>self.hierarchy_message(owner,c,op=="sendDown"),
            "request"=>self.query(owner,c),
            "npc"=>{self.allow(owner,"Npc")?;crate::npc::append_sdk(owner,c,self.out)},
            "sound"|"event"=>{
                let field=if op=="sound"{"sounds"}else{"events"};
                if self.out.get(field).is_none(){self.out[field]=json!([])}
                self.out[field].as_array_mut().ok_or("events and sounds must be arrays")?.push(c["value"].clone());Ok(())
            },
            "sequence"=>{
                crate::arcade::check_sequence(self.stage,&c["value"])?;
                self.out["sequence"]=c["value"].take();Ok(())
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
                self.target(owner,Ref::from(&target(c)?))?;
                Err(format!("unknown SDK effect {op}"))
            }
        }
    }
    /// Whether an owner may change the target of its command.
    fn target(&self,owner:&str,h:Ref)->Result<()>{
        self.store.find(h)?;
        if self.creators.get(h.id).is_some_and(|creator|creator!=owner){
            return Err(format!("only the creating owner can address provisional {}",h.id))
        }
        self.controls(owner,h.id)
    }
    /// A command that changes one actor.
    fn effect(&mut self,owner:&str,c:&mut Value)->Result<()>{
        let spec=self.module(owner);
        let written=c["target"].take();
        let owned;
        let h=if let Some(h)=Ref::of(&written){h}else{
            owned=serde_json::from_value(written.clone()).map_err(|_|"expected a typed entity reference")?;
            Ref::from(&owned)
        };
        self.target(owner,h)?;
        let id=h.id;
        match c["op"].as_str().unwrap_or(""){
            "change"=>self.change(spec,id,c["value"].take(),None),
            "destroy"=>{
                if let Some(root)=self.plan.pool_root_of.get(id){
                    return Err(format!("destroy pooled subtree via its root {root}"));
                }
                self.root_retires+=1;
                self.retire.insert(id.into());
                if self.stage.hierarchy.enabled{
                    for (cid,_) in self.stage.hierarchy.descendants(id,None){
                        if self.store.members.contains_key(&cid){self.retire.insert(cid);}
                    }
                }
                Ok(())
            },
            "enable"=>{
                let k=key(c)?;
                self.reserve(id,&format!("binding:{k}"))?;
                let b=self.store.members.get_mut(id).unwrap().bindings.get_mut(k).ok_or("no such binding")?;
                b.enabled=value(&c["value"])?;Ok(())
            }
            "add"=>self.component(spec,id,"add",c),
            "remove"=>self.component(spec,id,"remove",c),
            _=>self.component(spec,id,"write",c),
        }
    }
    fn update(&mut self,r:&mut Returned,reload:bool)->Result<()>{
        if r.streams.len()>32||!r.streams.keys().all(|k|valid_id(k)){return Err("invalid stream name or count".into())}
        if r.owner=="world"{
            if !r.state.is_object(){return Err("world state must be an object".into())}
            let state=if let Some(schema)=&self.plan.config.state_schema{schema.value("state",&r.state)?}else{r.state.take()};
            self.out["state"]=state;
            self.store.streams=std::mem::take(&mut r.streams);
            self.store.version=self.plan.config.version;
        }else{
            let inst=self.store.instance_mut(&r.owner).ok_or("binding vanished")?;
            let spec=&self.plan.config.behaviors[&inst.module];
            check_state(self.plan,self.stage,&inst.module,r)?;
            inst.state=r.state.take();
            inst.streams=std::mem::take(&mut r.streams);inst.version=spec.version;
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
    pub fn apply(&mut self,mut rows:Vec<Returned>,reload:bool,profile:&mut Profiler)->Result<()>{
        // All handler snapshots are from the same barrier. No effect can alter
        // the state seen by a later handler or its activation flags this tick.
        for row in &mut rows{
            if let Err(err)=self.update(row,reload){
                self.rejected(profile,&row.owner,None);
                return Err(err)
            }
        }
        lap("commit: states");
        for mut row in rows{
            if reload&&!row.commands.is_empty(){return Err(format!("{}: reload migration must be pure",row.owner))}
            for (i,cmd) in row.commands.iter_mut().enumerate(){
                let kept=match cmd{Command::Other(c) if profile.capture=>c.clone(),_=>Value::Null};
                if let Err(err)=self.command(&row.owner,cmd){
                    self.rejected(profile,&row.owner,Some((i,&kept)));
                    return Err(format!("{} command {i} {}: {err}",row.owner,cmd.op()))
                }
            }
        }
        lap("commit: commands");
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
        Ok(())
    }
}
