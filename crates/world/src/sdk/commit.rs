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
        "translation"|"rotation"|"scale"|"snap"|"flight"=>"Transform",
        "clip"|"seconds"|"animation"=>"Animation",
        "visible"|"opacity"|"sortOffset"|"billboard"|"tint"|"emission"|"roughness"|"metallic"|"wetness"|"wetnessDirect"|"layerBlend"|"layerBlendOffset"|"materials"=>"Visual",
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
/// A limit for games on the web, for the hardware that the game asks for.
fn cap(stage:&Stage,web_limit:usize)->usize{
    let budget=&stage.budgets.simulation;
    if budget.is_unconstrained(){crate::budgets::SAFE_MAX_COUNT}else{web_limit.saturating_mul(budget.vm_scale() as usize)}
}
/// Nothing stands for the world, which may write everything.
fn may(spec:Option<&Behavior>,k:&str)->Result<()>{
    if spec.is_some_and(|m|!m.write.contains(k)){return Err(format!("missing write capability for {k}"))}
    Ok(())
}
/// Check commands on the thread that made the call. What they are checked against is the same for
/// all calls of a tick, or [`Changeset`] looks at it again. The other commands stay as they are, and
/// so does one that must be refused, so that the error comes in its turn.
pub(super) fn prepare(store:&Storage,plan:&Plan,stage:&Stage,module:&str,tick:u32,row:&mut Returned){
    let spec=plan.config.behaviors.get(module);
    for command in &mut row.commands{
        let Command::Other(c)=command else{continue};
        if let Some(ready)=ready(store,plan,stage,spec,tick,&row.owner,c){*command=ready}
    }
}
fn ready(store:&Storage,plan:&Plan,stage:&Stage,spec:Option<&Behavior>,tick:u32,owner:&str,c:&mut Value)->Option<Command>{
    let op=match c["op"].as_str()?{
        "change"=>"change","write"=>"write","add"=>"add","remove"=>"remove",
        "send"=>"send","emit"=>"emit","sendUp"=>"sendUp","sendDown"=>"sendDown",
        "schedule"=>return timer(stage,tick,owner,c).ok().map(|(slot,timer)|Command::Schedule{slot,timer}),
        _=>return None,
    };
    if matches!(op,"send"|"emit"|"sendUp"|"sendDown"){
        let mut m=Message::of(store,plan,stage,spec,&Map::new(),owner,op,c).ok()?;
        // How many get a message to all is only clear in its turn.
        if !matches!(m.to,To::All){m.list=Some(m.to.list(store,plan,stage,&m.name).ok()?)}
        return Some(Command::Send{op,message:Box::new(m)})
    }
    let h=Ref::of(&c["target"])?;
    let member=store.find(h).ok()?;
    if !controls(plan,stage,owner,h.id){return None}
    if op!="change"{
        let k=key(c).ok()?;
        may(spec,k).ok()?;
        if !BUILTINS.contains(&k){
            let value=data(plan,&member.components,h.id,op,k,c["value"].clone()).ok()?;
            return Some(Command::Data{op,id:h.id.into(),key:k.into(),value})
        }
        if op!="write"||matches!(k,"Light"|"Emitter")||!c["value"].as_object()?.keys().all(|f|component_of(f)==Some(k)){return None}
    }else if !c["value"].as_object()?.keys().all(|f|component_of(f).is_some_and(|k|may(spec,k).is_ok())){return None}
    let (Value::String(id),Value::Object(fields))=(c["target"]["id"].take(),c["value"].take())else{return None};
    Some(Command::Set{op,id,fields})
}
/// The new value of a component that the game declares, or nothing if it goes.
fn data(plan:&Plan,held:&Map<String,Value>,id:&str,op:&str,k:&str,value:Value)->Result<Option<Value>>{
    let schema=plan.config.components.get(k).ok_or_else(||format!("unknown component {k}"))?;
    let old=held.get(k);
    if (op=="add")==old.is_some(){return Err(format!("{id}.{k} cannot {op} in its current state"))}
    if op=="remove"{return Ok(None)}
    let v=match old{
        Some(old) if schema.kind=="object"=>{
            let mut merged=old.clone();
            let Value::Object(patch)=value else{return Err("object patch required".into())};
            for(field,v)in patch{merged[field]=v;}
            merged
        }
        _=>value,
    };
    schema.take(Path::Field(&Path::Root(id),k),v).map(Some)
}
/// A timer and the key that it has among all.
fn timer(stage:&Stage,tick:u32,owner:&str,c:&Value)->Result<(String,Timer)>{
    let name=key(c)?;
    let delay=value::<u32>(&c["delay"])?.max(1);let interval=value::<u32>(&c["interval"])?;
    if delay>crate::MAX_PLAY_TICKS||interval>crate::MAX_PLAY_TICKS||crate::json_longer(&c["data"],cap(stage,2048)){return Err("timer outside allowed duration or data size".into())}
    Ok((format!("{owner}/{name}"),Timer{owner:owner.into(),key:name.into(),due:tick+delay,interval,data:c["data"].clone()}))
}
/// A message that has passed its checks.
#[derive(Default)]
pub(super) struct Message{
    name:String,data:Value,sender:Option<Handle>,to:To,
    /// Who gets it, unless a command before it changed that.
    list:Option<Vec<String>>,
}
#[derive(Default)]
enum To{
    #[default]World,
    All,
    Actor{id:String,binding:String},
    /// Those above or below an actor in the scene.
    Tree{id:String,down:bool,depth:Option<usize>,tags:Vec<String>},
}
impl Message{
    #[allow(clippy::too_many_arguments)]
    fn of(store:&Storage,plan:&Plan,stage:&Stage,spec:Option<&Behavior>,creators:&Map<String,String>,owner:&str,op:&str,c:&Value)->Result<Self>{
        let tree=matches!(op,"sendUp"|"sendDown");
        if tree&&!plan.config.uses_scene_graph(){
            return Err("scene_graph_disabled: enable play.sdk.sceneGraph or sdk.version >= 2".into());
        }
        let name=key(c)?;
        let schema=plan.config.events.get(name).ok_or_else(||format!("unknown event {name}"))?;
        if spec.is_some_and(|m|!m.publish.contains(name)){return Err(format!("publish {name} not declared"))}
        let data=schema.value(name,&c["data"])?;
        let payload_limit=cap(stage,4096);
        if crate::json_longer(&data,payload_limit){return Err(format!("message payload exceeds {payload_limit} bytes"))}
        let to=if op=="emit"{To::All}else if !tree&&c["target"].is_null(){To::World}else{
            let h=target(c)?;
            store.resolve(&h)?;
            if creators.get(&h.id).is_some_and(|creator|creator!=owner){
                return Err(format!("only the creating owner can address provisional {}",h.id))
            }
            if tree{To::Tree{id:h.id,down:op=="sendDown",depth:depth(c)?,tags:tags(c)?}}
            else{To::Actor{id:h.id,binding:c["binding"].as_str().unwrap_or("").into()}}
        };
        let sender=owner.split_once('/').map(|(id,_)|store.members[id].handle.clone());
        Ok(Self{name:name.into(),data,sender,to,list:None})
    }
}
fn depth(c:&Value)->Result<Option<usize>>{
    let Some(v)=c.get("maxDepth").filter(|v|!v.is_null())else{return Ok(None)};
    let d=v.as_u64().ok_or("maxDepth must be an integer 1..32")? as usize;
    if !(1..=32).contains(&d){return Err("maxDepth must be 1..32".into())}
    Ok(Some(d))
}
fn tags(c:&Value)->Result<Vec<String>>{
    let Some(v)=c.get("tags").filter(|v|!v.is_null())else{return Ok(vec![])};
    let list:Vec<String>=value(v)?;
    if list.len()>32||list.iter().any(|t|t.is_empty()||t.len()>96){return Err("tags filter accepts up to 32 nonempty tag strings".into())}
    Ok(list)
}
impl To{
    /// The behaviors that get a message now.
    fn list(&self,store:&Storage,plan:&Plan,stage:&Stage,name:&str)->Result<Vec<String>>{
        let hears=|b:&Instance|b.enabled&&plan.config.behaviors[&b.module].subscribe.contains(name);
        Ok(match self{
            Self::World=>vec!["world".into()],
            Self::All=>{
                let mut list=plan.subscribers.get(name).cloned().unwrap_or_default();
                list.retain(|a|store.instance(a).is_some_and(|b|b.enabled));
                list.push("world".into());list
            }
            Self::Actor{id,binding}=>{
                let list=store.members[id].bindings.iter().filter(|(k,b)|(binding.is_empty()||binding==*k)&&hears(b))
                    .map(|(k,_)|format!("{id}/{k}")).collect::<Vec<_>>();
                if list.is_empty(){return Err(format!("missing_subscriber {id} for {name}"))}
                list
            }
            Self::Tree{id,down,depth,tags}=>{
                let entities:Vec<String>=if *down{
                    stage.hierarchy.descendants(id,*depth).into_iter().map(|(id,_)|id).collect()
                }else{
                    let mut anc=stage.hierarchy.ancestors(id);
                    if let Some(limit)=depth{anc.truncate(*limit);}
                    anc
                };
                let mut list=vec![];
                for eid in entities{
                    let Some(member)=store.members.get(&eid)else{continue};
                    if !tags.is_empty(){
                        let etags=stage.actors.tags(&eid);
                        if !tags.iter().any(|t|etags.contains(t)){continue}
                    }
                    list.extend(member.bindings.iter().filter(|(_,b)|hears(b)).map(|(k,_)|format!("{eid}/{k}")));
                }
                list
            }
        })
    }
}
/// What the log says of a message.
#[derive(Serialize)]
struct Sent<'a>{to:&'a str,from:&'a str,name:&'a str,sequence:u32,#[serde(skip_serializing_if="Option::is_none")]scope:Option<&'a str>}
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
    creators:Map<String,String>,
    /// Actors came, or behaviors went on or off, so other ones may get a message.
    moved:bool,
    root_births:usize,root_retires:usize,queries:usize,visits:usize,commands:usize,results:Map<String,Value>,
}
impl<'a> Changeset<'a>{
    pub(super) fn new(store:&'a mut Storage,game:&'a mut Arcade,nav:&'a Navigation,plan:&'a Plan,stage:&'a Stage,step:&'a mut Step,tick:u32,seed:u32,out:&'a mut Value,scene:scene::Reservation)->Result<Self>{
        if !out.is_object(){return Err("world step must return an object".into())}
        if let Some(actors)=out.get("actors"){
            // A member already names an actor. Only a stage with pools
            // needs a second lookup to distinguish their roots.
            let pooled=!plan.pools.is_empty();
            for (id,change) in actors.as_object().ok_or("actors must be a map")?{
                if !store.members.contains_key(id)||pooled&&stage.actors[id.as_str()].pool.is_some(){return Err(format!("{id}: pooled actors require live handles"))}
                if !change.is_object(){return Err("actor intent must be an object".into())}
            }
        }else{out["actors"]=json!({});}
        Ok(Self{seed,store,game,nav,plan,stage,step,tick,out,writes:Set::new(),retire:Set::new(),cache:scene.cache,poses:Default::default(),creators:Map::new(),moved:false,root_births:0,root_retires:0,queries:scene.queries,visits:0,commands:0,results:Map::new()})
    }
    fn cap(&self,web_limit:usize)->usize{cap(self.stage,web_limit)}
    fn log(&mut self,kind:&str,detail:&impl Serialize)->Result<()>{
        if self.step.events.len()>=self.cap(512){return Err("SDK event budget exceeded".into())}
        let detail=serde_json::to_string(detail).map_err(|e|e.to_string())?;
        self.step.events.push(Event{tick:self.tick,kind:kind.into(),detail});Ok(())
    }
    fn module(&self,owner:&str)->Option<&'a Behavior>{
        self.store.instance(owner).and_then(|inst|self.plan.config.behaviors.get(&inst.module))
    }
    fn controls(&self,owner:&str,id:&str)->Result<()>{
        if self.creators.get(id).is_some_and(|name|name==owner)||controls(self.plan,self.stage,owner,id){return Ok(())}
        Err(format!("no control over {id}"))
    }
    fn allow(&self,owner:&str,k:&str)->Result<()>{may(self.module(owner),k)}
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
            may(spec,component)?;
            self.set(id.into(),[(k,val)].into_iter().collect())?;
        }
        Ok(())
    }
    fn component(&mut self,spec:Option<&Behavior>,id:&str,op:&str,c:&mut Value)->Result<()>{
        let value=c["value"].take();
        let k=key(c)?;
        may(spec,k)?;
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
        let member=self.store.members.get(id).ok_or("missing component target")?;
        let value=data(self.plan,&member.components,id,op,k,value)?;
        self.put(id,k,value)
    }
    fn put(&mut self,id:&str,k:&str,value:Option<Value>)->Result<()>{
        let held=&mut self.store.members.get_mut(id).ok_or("missing component target")?.components;
        match (value,held.get_mut(k)){
            (Some(v),Some(old))=>*old=v,
            (Some(v),None)=>{held.insert(k.into(),v);}
            (None,_)=>{held.remove(k);}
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
                "translation"|"rotation"|"scale"|"flight"|"visible"|"opacity"|"sortOffset"|"billboard"|"tint"|"emission"|"roughness"|"metallic"|"wetness"|"wetnessDirect"|"layerBlend"|"layerBlendOffset"|"materials"|"clip"|"seconds"=>{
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
        self.root_births+=1;self.moved=true;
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
            self.log("entity.spawn",&json!({"owner":owner,"handle":h,"prefab":pool}))
        }else{
            self.log("entity.spawn",&json!({"owner":owner,"handle":h,"prefab":pool,"children":child_handles}))
        }
    }
    fn message(&mut self,owner:&str,c:&Value,op:&str)->Result<()>{
        let m=Message::of(self.store,self.plan,self.stage,self.module(owner),&self.creators,owner,op,c)?;
        self.deliver(owner,m)
    }
    fn deliver(&mut self,owner:&str,m:Message)->Result<()>{
        let list=match m.list{
            Some(list) if !self.moved=>list,
            _=>m.to.list(self.store,self.plan,self.stage,&m.name)?,
        };
        let scope=match m.to{To::Tree{down,..}=>Some(if down{"down"}else{"up"}),_=>None};
        let queue_limit=self.cap(512);
        // The last one gets the message itself.
        let mut rest=Some((m.sender,m.name,m.data));
        let last=list.len().saturating_sub(1);
        for (i,target) in list.into_iter().enumerate(){
            if self.store.queue.len()>=queue_limit{return Err("message delivery budget exceeded".into())}
            self.store.serial=self.store.serial.checked_add(1).ok_or("message counter exhausted")?;
            let sequence=self.store.serial;
            let Some((sender,name,data))=(if i==last{rest.take()}else{rest.clone()})else{break};
            self.log("message.sent",&Sent{to:&target,from:owner,name:&name,sequence,scope})?;
            self.store.queue.push(Envelope{tick:self.tick,sequence,source:owner.into(),sender,target,name,data});
        }
        Ok(())
    }
    fn schedule(&mut self,slot:String,timer:Timer)->Result<()>{
        self.store.timers.insert(slot,timer);
        if self.store.timers.len()>self.cap(1024){return Err("too many live timers".into())}
        Ok(())
    }
    fn cancel(&mut self,owner:&str,c:&Value)->Result<()>{
        let name=key(c)?;
        let removed=self.store.timers.remove(&format!("{owner}/{name}")).is_some();
        self.log("timer.cancelled",&json!({"owner":owner,"key":name,"removed":removed}))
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
                    actors:&self.stage.actors,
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
            Command::Data{id,key,value,..}=>{
                self.reserve(id,&format!("data:{key}"))?;
                return self.put(id,key,value.take())
            }
            Command::Send{message,..}=>return self.deliver(owner,std::mem::take(&mut **message)),
            Command::Schedule{slot,timer}=>return self.schedule(std::mem::take(slot),std::mem::take(timer)),
            Command::Other(c)=>c,
        };
        let op=c["op"].as_str().ok_or("expected intent")?;
        if matches!(op,"change"|"write"|"add"|"remove"|"destroy"|"enable"){return self.effect(owner,c)}
        match op{
            "spawn"=>self.spawn(owner,c),
            "schedule"=>{let (slot,timer)=timer(self.stage,self.tick,owner,c)?;self.schedule(slot,timer)}
            "cancel"=>self.cancel(owner,c),
            "emit"|"send"|"sendUp"|"sendDown"=>self.message(owner,c,op),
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
                b.enabled=value(&c["value"])?;self.moved=true;Ok(())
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
            self.log("entity.destroy",&json!({"handle":member.handle}))?
        }
        if !reload{self.store.results=std::mem::take(&mut self.results);}
        Ok(())
    }
}
