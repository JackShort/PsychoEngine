//! Psychoscript gameplay SDK. All durable data lives in the world. A behavior
//! receives a fresh, bounded view and may only return proposed changes to Rust.
mod schema;
mod projection;
pub use projection::{ActorView,ViewMode,Projection};
#[cfg(test)]mod tests;
pub use schema::Schema;
mod dispatch;
mod commit;
mod profile;
pub(crate) mod extensions;
pub(crate) mod library;
mod instrumentation;
pub(crate) use instrumentation::Cut;
pub(crate) mod metrics;
pub(crate) mod scene;
pub(crate) mod world_view;
pub use profile::Profiler;
use crate::{Arcade,BodyAction,Driver,Navigation,Presentation,Project,OrderPolicy,Result,Stage,Step,Event,valid_id};
use serde::{Deserialize,Serialize};
use serde_json::{Value,json};
use std::collections::{BTreeMap as Map,BTreeSet as Set};

#[derive(Default,Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(default,deny_unknown_fields,rename_all="camelCase")]
pub struct Config {
    pub version:u32,
    pub state_schema:Option<Schema>,
    /// Preserve binary32 payloads across the VM and typed extension boundary.
    #[serde(skip_serializing_if="std::ops::Not::not")]pub preserve_f32:bool,
    /// Opt into UE6-style Scene Graph traversal, hierarchy-scoped events and uniform subtree simulation.
    #[serde(skip_serializing_if="std::ops::Not::not")]pub scene_graph:bool,
    #[serde(skip_serializing_if="Option::is_none")]pub actor_view:Option<ActorView>,
    pub components:Map<String,Schema>,
    pub events:Map<String,Schema>,
    pub behaviors:Map<String,Behavior>,
    pub queries:Map<String,Value>,
    #[serde(skip_serializing_if="Map::is_empty")]pub libraries:Map<String,String>,
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(default,deny_unknown_fields,rename_all="camelCase")]
pub struct Behavior{
    pub script:String,
    pub version:u32,
    pub interval:u32,
    pub priority:i16,
    pub batch:bool,
    pub budget:u32,
    pub params:Schema,
    pub state:Schema,
    pub read:Set<String>,
    pub write:Set<String>,
    pub subscribe:Set<String>,
    pub publish:Set<String>,
    pub hooks:Set<String>,
    pub spawn:Set<String>,
    #[serde(skip_serializing_if="Set::is_empty")]pub plugins:Set<String>,
}
impl Default for Behavior{
    fn default()->Self{
        let object=Schema{kind:"object".into(),..Default::default()};
        Self{script:String::new(),version:1,interval:1,priority:0,batch:false,budget:50000,
            params:object.clone(),state:object,read:Set::new(),write:Set::new(),subscribe:Set::new(),
            publish:Set::new(),hooks:Set::new(),spawn:Set::new(),plugins:Set::new()}
    }
}
#[derive(Default,Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(default,deny_unknown_fields,rename_all="camelCase")]
pub struct Binding{
    pub module:String,pub params:Value,pub state:Value,pub disabled:bool,
    pub controls:Set<String>,
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq,Ord,PartialOrd)]
#[serde(deny_unknown_fields)]
pub struct Handle{pub world:String,pub id:String,pub generation:u32}

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase")]
pub struct Instance{
    pub module:String,pub version:u32,pub state:Value,pub enabled:bool,
    pub streams:Map<String,u32>,pub started:bool,pub active:bool,pub reload:Option<u32>,
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase")]
pub struct Member{
    pub handle:Handle,pub components:Map<String,Value>,pub bindings:Map<String,Instance>,
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase")]
pub struct Timer{
    pub owner:String,pub key:String,pub due:u32,pub interval:u32,pub data:Value,
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase")]
pub struct Envelope{
    pub tick:u32,pub sequence:u32,pub source:String,pub sender:Option<Handle>,
    pub target:String,pub name:String,pub data:Value,
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase")]
pub struct Storage{
    pub version:u32,pub members:Map<String,Member>,pub generations:Map<String,u32>,
    pub timers:Map<String,Timer>,pub queue:Vec<Envelope>,pub streams:Map<String,u32>,
    pub results:Map<String,Value>,pub serial:u32,pub reload:Option<u32>,
}
#[derive(Clone,Debug)]
pub struct Plan{
    pub world:String,pub config:Config,pub tags:Map<String,Vec<String>>,
    pub(crate) game_script:String,
    pub base_mass:Map<String,crate::physics::MassProperties>,
    pub base:Map<String,Presentation>,
    pub base_locals:Map<String,crate::Transform>,
    pub pools:Map<String,Vec<String>>,
    /// Pooled root ID -> ordered descendant IDs (topological order).
    pub pool_subtrees:Map<String,Vec<String>>,
    /// Pooled descendant ID -> pooled root ID.
    pub pool_root_of:Map<String,String>,
    /// Pooled root ID -> { relative node key/path -> child entity ID }.
    pub node_keys:Map<String,Map<String,String>>,
    pub subscribers:Map<String,Vec<String>>,
}
pub const HOOKS:&[&str]=&["onSpawn","onStart","onEnable","onDisable","onDestroy","onTick","onBatch",
    "onMessage","onTimer","onContact","onTrigger","onReload","onMarker","migrate","onDecide","onDecideBatch"];
pub const BUILTINS:&[&str]=&["Transform","Body","Visual","Driver","Animation","Light","Emitter","Npc","Level"];
fn check_names<'a>(names:impl IntoIterator<Item=&'a String>)->Result<()>{
    for k in names{if !valid_id(k)||matches!(k.as_str(),"constructor"|"prototype"|"__proto__"|"world"){return Err(format!("invalid SDK name {k}"))}}Ok(())
}
impl Config{
    pub fn uses_scene_graph(&self)->bool{self.scene_graph||self.version>=2}
    pub fn validate(&self)->Result<()>{
        if self.version==0||self.behaviors.len()>64||self.components.len()>128||self.events.len()>128||self.queries.len()>32||self.to_string_len()>128*1024{return Err("SDK needs version >= 1, up to 64 modules, 128 components/events and 32 queries within 128 KiB".into())}
        if self.libraries.len()>64{return Err("SDK library count exceeds 64".into())}
        check_names(self.components.keys().chain(self.events.keys()).chain(self.behaviors.keys()).chain(self.queries.keys()).chain(self.libraries.keys()).chain(self.libraries.values()))?;
        if let Some(view)=&self.actor_view{view.validate(self)?;}
        if let Some(s)=&self.state_schema{s.definition("state",0)?;}
        for(k,s)in self.components.iter().chain(&self.events){s.definition(k,0)?;}
        for key in self.components.keys(){if BUILTINS.contains(&key.as_str()){return Err(format!("{key} is a built-in component"))}}
        for (k,m) in &self.behaviors{
            if !valid_id(&m.script)||m.version==0||!(1..=36000).contains(&m.interval)||!(64..=250000).contains(&m.budget){
                return Err(format!("module {k} needs a script, positive version, interval 1..36000 and budget 64..250000"))
            }
            m.params.definition(&format!("{k}.params"),0)?;m.state.definition(&format!("{k}.state"),0)?;
            for id in m.read.iter().chain(&m.write){if !self.components.contains_key(id)&&!BUILTINS.contains(&id.as_str()){return Err(format!("{k}: unknown component {id}"))}}
            for id in m.subscribe.iter().chain(&m.publish){if !self.events.contains_key(id){return Err(format!("{k}: unknown event {id}"))}}
            for id in &m.hooks{if !HOOKS.contains(&id.as_str()){return Err(format!("{k}: unknown callback {id}"))}}
        }
        Ok(())
    }
    fn to_string_len(&self)->usize{serde_json::to_vec(self).map_or(usize::MAX,|v|v.len())}
    pub fn validate_project(&self,p:&Project)->Result<()>{
        if let Some(npc)=p.game.play.as_ref().and_then(|play|play.npc.as_ref()){npc.validate_project(p)?;}
        self.validate()?;
        for (id,script) in &self.libraries{
            if !p.scripts.contains_key(script){return Err(format!("library {id}: missing script {script}"))}
        }
        let mut count=0;
        for(k,m)in &self.behaviors{
            for id in &m.plugins{
                if !p.game.play.as_ref().is_some_and(|v|v.plugins.contains_key(id)){return Err(format!("behavior {k}: uninstalled plugin {id}"))}
            }
            if !p.scripts.contains_key(&m.script){return Err(format!("behavior {k}: missing script {}",m.script))}
        }
        for e in &p.scene.entities{
            if let Some(d)=&e.components.driver{
                let key=&e.id;
                if d.bindings.len()>16||d.components.len()>64{return Err(format!("{key}: binding or component budget exceeded"))}
                check_names(d.bindings.keys().chain(d.components.keys()))?;
                if let Some(pool)=&d.pool{check_names([pool])?;}
                for (id,b) in &d.bindings{
                    count+=1;
                    let m=self.behaviors.get(&b.module).ok_or_else(||format!("{key}/{id}: unknown behavior {}",b.module))?;
                    m.params.value(&format!("{key}/{id}.params"),&b.params)?;
                    m.state.value(&format!("{key}/{id}.state"),&b.state)?;
                    for other in &b.controls{
                        if p.by_id(other).is_none_or(|e|!self.uses_scene_graph()&&e.components.driver.is_none()&&e.components.body.is_none()&&e.components.extensions.is_empty()){return Err(format!("{key}/{id}: missing controlled actor {other}"))}
                    }
                }
                for(k,v)in &d.components{
                    self.components.get(k).ok_or_else(||format!("{key}: missing component schema {k}"))?.value(&format!("{key}.{k}"),v)?;
                }
            }
        }
        let slot_limit=p.budgets().simulation.sdk_slots;
        if count>slot_limit{return Err(format!("simulation.sdkSlots budget exceeded: observed {count} authored bindings, limit {slot_limit}"))}
        if let Some(s)=&self.state_schema{s.value("state",&p.game.play.as_ref().unwrap().state)?;}
        Ok(())
    }
}
impl Plan{
    pub fn new(p:&Project)->Option<Self>{
        let config=p.game.play.as_ref()?.sdk.clone()?;
        let actor_ids=crate::arcade::scene_graph_actor_ids(p);
        let hierarchy=crate::arcade::SceneHierarchy::from_project(p,&actor_ids);
        let by_id:Map<&str,&crate::Entity>=p.scene.entities.iter().map(|e|(e.id.as_str(),e)).collect();
        let mut base_mass=Map::new();
        let mut base=Map::new();let mut base_locals=Map::new();
        let mut tags=Map::new();let mut pools=Map::<String,Vec<String>>::new();
        let mut subscribers=Map::<String,Vec<String>>::new();
        for id in &hierarchy.order{
            let Some(e)=by_id.get(id.as_str()) else {continue};
            let c=&e.components;
            let (t,rotation,scale)=if hierarchy.enabled && let Some(pid)=hierarchy.parents.get(id){
                let local=crate::Transform{
                    translation:c.transform.translation,
                    rotation:glam::Quat::from_array(c.transform.rotation).normalize().to_array(),
                    scale:c.transform.scale,
                };
                let world=if let Some(parent_pose)=base.get(pid){
                    crate::arcade::compose_world_pose(parent_pose,&local)
                }else{
                    (local.translation,local.rotation,local.scale)
                };
                base_locals.insert(e.id.clone(),local);
                world
            }else{
                let mut t=c.transform.translation;t[1]+=p.game.terrain().height(t[0],t[2]);
                (t,glam::Quat::from_array(c.transform.rotation).normalize().to_array(),c.transform.scale)
            };
            let pose=Presentation{light:c.light.as_ref().map(|v|v.runtime()),emitter:c.emitter.as_ref().map(Into::into),translation:t,rotation,
                scale,visible:c.visual.as_ref().is_none_or(|v|v.visible),
                section_mask:c.visual.as_ref().map_or(u32::MAX,|v|v.section_mask),
                clip:c.visual.as_ref().and_then(|v|v.clip.clone()),..Default::default()};
            base.insert(e.id.clone(),pose);
            tags.insert(e.id.clone(),e.tags.clone());
            if let Some(d)=&c.driver{
                if let Some(name)=&d.pool{
                    pools.entry(name.clone()).or_default().push(e.id.clone());
                }
                for(k,b)in &d.bindings{
                    if let Some(m)=config.behaviors.get(&b.module){
                        for ev in &m.subscribe{subscribers.entry(ev.clone()).or_default().push(format!("{}/{k}",e.id));}
                    }
                }
            }
        }
        let mut pool_subtrees=Map::<String,Vec<String>>::new();
        let mut pool_root_of=Map::<String,String>::new();
        let mut node_keys=Map::<String,Map<String,String>>::new();
        for slots in pools.values(){
            for root_id in slots{
                if let Some(body)=by_id.get(root_id.as_str()).and_then(|e|e.components.body.as_ref()).filter(|b|b.kind==crate::BodyKind::Dynamic){
                    base_mass.insert(root_id.clone(),crate::physics::MassProperties::of(body));
                }
                let desc=hierarchy.descendants(root_id,None);
                if !desc.is_empty(){
                    let mut sub=Vec::with_capacity(desc.len());
                    let mut keys=Map::new();
                    if let Some(inst)=p.scene.instances.get(root_id){
                        for (path,eid) in &inst.nodes{
                            if !path.is_empty(){keys.insert(path.clone(),eid.clone());}
                        }
                    }
                    let prefix=format!("{root_id}--");
                    for (cid,_) in desc{
                        pool_root_of.insert(cid.clone(),root_id.clone());
                        if let Some(body)=by_id.get(cid.as_str()).and_then(|e|e.components.body.as_ref()).filter(|b|b.kind==crate::BodyKind::Dynamic){
                            base_mass.insert(cid.clone(),crate::physics::MassProperties::of(body));
                        }
                        if let Some(tail)=cid.strip_prefix(&prefix){
                            keys.entry(tail.to_string()).or_insert_with(||cid.clone());
                            let slash=tail.replace("--","/");
                            keys.entry(slash).or_insert_with(||cid.clone());
                        }
                        if let Some(name)=hierarchy.names.get(&cid){
                            keys.entry(name.clone()).or_insert_with(||cid.clone());
                        }
                        sub.push(cid);
                    }
                    pool_subtrees.insert(root_id.clone(),sub);
                    node_keys.insert(root_id.clone(),keys);
                }
            }
        }
        for list in pools.values_mut().chain(subscribers.values_mut()){list.sort()}
        Some(Self{world:p.game.id.clone(),game_script:p.game.rules.clone(),config,tags,base,base_locals,base_mass,pools,pool_subtrees,pool_root_of,node_keys,subscribers})
    }
    pub(crate) fn member(&self,id:&str,d:&Driver,generation:u32)->Result<Member>{
        let mut components=Map::new();let mut bindings=Map::new();
        for (k,v) in &d.components{components.insert(k.clone(),self.config.components[k].value(&format!("{id}.{k}"),v)?);}
        for (key,b)in &d.bindings{
            let m=&self.config.behaviors[&b.module];
            let state=m.state.value(&format!("{id}/{key}.state"),&b.state)?;
            bindings.insert(key.clone(),Instance{module:b.module.clone(),version:m.version,state,enabled:!b.disabled,started:false,active:false,streams:Map::new(),reload:None});
        }
        Ok(Member{handle:Handle{world:self.world.clone(),id:id.into(),generation},components,bindings})
    }
    /// Build an SDK plan directly from projected entities and terrain for incremental
    /// streamed region updates, matching `Plan::new` bit-for-bit without cloning `Project`.
    pub(crate) fn from_stream_entities(
        world: &str,
        game_script: &str,
        config: Config,
        entities: &[crate::Entity],
        terrain: &crate::Terrain,
        hierarchy: &crate::arcade::SceneHierarchy,
    ) -> Self {
        let by_id: Map<&str, &crate::Entity> = entities.iter().map(|e| (e.id.as_str(), e)).collect();
        let mut base_mass = Map::new();
        let mut base = Map::new();
        let mut base_locals = Map::new();
        let mut tags = Map::new();
        let mut pools = Map::<String, Vec<String>>::new();
        let mut subscribers = Map::<String, Vec<String>>::new();
        for id in &hierarchy.order {
            let Some(e) = by_id.get(id.as_str()) else { continue };
            let c = &e.components;
            let (t, rotation, scale) = if hierarchy.enabled && let Some(pid) = hierarchy.parents.get(id) {
                let local = crate::Transform {
                    translation: c.transform.translation,
                    rotation: glam::Quat::from_array(c.transform.rotation).normalize().to_array(),
                    scale: c.transform.scale,
                };
                let world_pose = if let Some(parent_pose) = base.get(pid) {
                    crate::arcade::compose_world_pose(parent_pose, &local)
                } else {
                    (local.translation, local.rotation, local.scale)
                };
                base_locals.insert(e.id.clone(), local);
                world_pose
            } else {
                let mut t = c.transform.translation;
                t[1] += terrain.height(t[0], t[2]);
                (
                    t,
                    glam::Quat::from_array(c.transform.rotation).normalize().to_array(),
                    c.transform.scale,
                )
            };
            let pose = Presentation {
                light: c.light.as_ref().map(|v| v.runtime()),
                emitter: c.emitter.as_ref().map(Into::into),
                translation: t,
                rotation,
                scale,
                visible: c.visual.as_ref().is_none_or(|v| v.visible),
                section_mask: c.visual.as_ref().map_or(u32::MAX, |v| v.section_mask),
                clip: c.visual.as_ref().and_then(|v| v.clip.clone()),
                ..Default::default()
            };
            base.insert(e.id.clone(), pose);
            tags.insert(e.id.clone(), e.tags.clone());
            if let Some(d) = &c.driver {
                if let Some(name) = &d.pool {
                    pools.entry(name.clone()).or_default().push(e.id.clone());
                }
                for (k, b) in &d.bindings {
                    if let Some(m) = config.behaviors.get(&b.module) {
                        for ev in &m.subscribe {
                            subscribers.entry(ev.clone()).or_default().push(format!("{}/{k}", e.id));
                        }
                    }
                }
            }
        }
        let mut pool_subtrees = Map::<String, Vec<String>>::new();
        let mut pool_root_of = Map::<String, String>::new();
        let mut node_keys = Map::<String, Map<String, String>>::new();
        for slots in pools.values() {
            for root_id in slots {
                if let Some(body) = by_id
                    .get(root_id.as_str())
                    .and_then(|e| e.components.body.as_ref())
                    .filter(|b| b.kind == crate::BodyKind::Dynamic)
                {
                    base_mass.insert(root_id.clone(), crate::physics::MassProperties::of(body));
                }
                let desc = hierarchy.descendants(root_id, None);
                if !desc.is_empty() {
                    let mut sub = Vec::with_capacity(desc.len());
                    let mut keys = Map::new();
                    let prefix = format!("{root_id}--");
                    for (cid, _) in desc {
                        pool_root_of.insert(cid.clone(), root_id.clone());
                        if let Some(body) = by_id
                            .get(cid.as_str())
                            .and_then(|e| e.components.body.as_ref())
                            .filter(|b| b.kind == crate::BodyKind::Dynamic)
                        {
                            base_mass.insert(cid.clone(), crate::physics::MassProperties::of(body));
                        }
                        if let Some(tail) = cid.strip_prefix(&prefix) {
                            keys.entry(tail.to_string()).or_insert_with(|| cid.clone());
                            let slash = tail.replace("--", "/");
                            keys.entry(slash).or_insert_with(|| cid.clone());
                        }
                        if let Some(name) = hierarchy.names.get(&cid) {
                            keys.entry(name.clone()).or_insert_with(|| cid.clone());
                        }
                        sub.push(cid);
                    }
                    pool_subtrees.insert(root_id.clone(), sub);
                    node_keys.insert(root_id.clone(), keys);
                }
            }
        }
        for list in pools.values_mut().chain(subscribers.values_mut()) {
            list.sort();
        }
        Self {
            world: world.into(),
            game_script: game_script.into(),
            config,
            tags,
            base,
            base_locals,
            base_mass,
            pools,
            pool_subtrees,
            pool_root_of,
            node_keys,
            subscribers,
        }
    }
    pub fn start(&self,game:&mut Arcade,stage:&Stage)->Result<()>{
        if let Some(schema)=&self.config.state_schema{game.state=schema.value("state",&game.state)?}
        let slot_limit=stage.budgets.simulation.sdk_slots;
        if stage.actors.len()>slot_limit{
            return Err(format!("simulation.sdkSlots budget exceeded: observed {} scripted slots, limit {slot_limit} (raise game.budgets.simulation.sdkSlots)",stage.actors.len()))
        }
        game.telemetry.record_sdk_slots(stage.actors.len());
        let mut members=Map::new();let mut generations=Map::new();
        for(id,d)in &stage.actors{
            if d.pool.is_some()||self.pool_root_of.contains_key(id){
                generations.insert(id.clone(),0);
                if let Some(pose)=game.poses.get_mut(id){pose.visible=false}
                if game.physics.body(id).is_some(){game.physics.apply(id,BodyAction::Enabled(false))?;}
            }else{
                generations.insert(id.clone(),1);
                members.insert(id.clone(),self.member(id,d,1)?);
            }
        }
        game.previous=game.poses.clone();
        game.sdk=Some(Storage{version:self.config.version,members,generations,timers:Map::new(),queue:vec![],streams:Map::new(),results:Map::new(),serial:0,reload:None});
        Ok(())
    }
}
impl Storage{
    pub fn resolve(&self,h:&Handle)->Result<&Member>{
        self.members.get(&h.id).filter(|a|a.handle==*h).ok_or_else(||format!("stale_reference {}#{} in {}",h.id,h.generation,h.world))
    }
    /// Spawn a newly loaded streamed cell entity into SDK storage with a strictly monotonic generation.
    pub(crate) fn spawn_stream_member(&mut self, plan: &Plan, id: &str, d: &Driver, tick: u32) -> Result<()> {
        if self.members.contains_key(id) {
            return Ok(());
        }
        let prev = self.generations.get(id).copied().unwrap_or(0);
        let generation = prev.max(tick).checked_add(1).ok_or("SDK generation exhausted")?;
        let member = plan.member(id, d, generation)?;
        self.generations.insert(id.to_string(), generation);
        self.members.insert(id.to_string(), member);
        Ok(())
    }
    /// Retire a released streamed cell entity from SDK storage, timers, pending messages, and results.
    pub(crate) fn release_stream_member(&mut self, id: &str, forget_generation: bool) {
        self.members.remove(id);
        if forget_generation {
            self.generations.remove(id);
        }
        let prefix = format!("{id}/");
        self.timers.retain(|_, t| !t.owner.starts_with(&prefix));
        self.queue.retain(|msg| !msg.target.starts_with(&prefix));
        self.results.retain(|owner, _| !owner.starts_with(&prefix));
    }
    fn instance(&self,owner:&str)->Option<&Instance>{
        let(id,k)=owner.split_once('/')?;self.members.get(id)?.bindings.get(k)
    }
    fn instance_mut(&mut self,owner:&str)->Option<&mut Instance>{
        let(id,k)=owner.split_once('/')?;self.members.get_mut(id)?.bindings.get_mut(k)
    }
}
/// Link library factories into the normal gameplay sandbox. No factory runs
/// until requested. Stateful libraries receive a fresh scope on every call;
/// pure data and verified stateless helper libraries are lazily evaluated once
/// per VM, deep-frozen, and reused deterministically across calls and ticks.
#[cfg(any(feature="compiler",test))]
pub fn library_factories(project:&Project)->Result<String>{
    let mut text=String::new();
    if let Some(sdk)=project.game.play.as_ref().and_then(|v|v.sdk.as_ref()).filter(|s|!s.libraries.is_empty()){
        text.push_str("\nfunction useLibrary(name){\n");
        for (id,key) in &sdk.libraries{
            let script=project.scripts.get(key).ok_or_else(||format!("library {id}: missing script {key}"))?;
            library::reject_internal_names(script,&format!("library {id}"))?;
            text.push_str(&library::emit_arm(id,script));
        }
        text.push_str("throw new Error('unknown gameplay library '+name)\n}\n");
    }
    Ok(text)
}
/// The runtime wrapper compiles once and ships as portable bytecode.
#[cfg(any(feature="compiler",test))]
pub fn link(project:&Project,game:&str)->Result<String>{
    library::reject_internal_names(game,"game")?;
    let Some(sdk)=project.game.play.as_ref().and_then(|p|p.sdk.as_ref())else{
        if game.len()>crate::MAX_USER_GAMEPLAY_BYTES{
            return Err(format!(
                "gameplay script exceeds {} KiB ({} / {} bytes)",
                crate::MAX_USER_GAMEPLAY_BYTES/1024,
                game.len(),
                crate::MAX_USER_GAMEPLAY_BYTES,
            ));
        }
        return Ok(game.into());
    };
    sdk.validate_project(project)?;
    let mut text=String::from(include_str!("sdk/api.psy"));
    crate::plugins::simulation::script::link(&mut text,project.game.play.as_ref().unwrap())?;
    let prelude_bytes=text.len();
    let mut lib_parts=Vec::new();
    let mut libs_bytes=0usize;
    for (id,key) in &sdk.libraries{
        let script=project.scripts.get(key).ok_or_else(||format!("library {id}: missing script {key}"))?;
        libs_bytes+=script.len();
        lib_parts.push((id.as_str(),script.len()));
    }
    let mut behavior_parts=Vec::new();
    let mut behaviors_bytes=0usize;
    for (name,module) in &sdk.behaviors{
        let script=&project.scripts[&module.script];
        library::reject_internal_names(script,&format!("behavior {name}"))?;
        let len=script.len();
        behaviors_bytes+=len;
        behavior_parts.push((name.as_str(),len));
    }
    let game_bytes=game.len();
    let user_bytes=game_bytes+libs_bytes+behaviors_bytes;
    if user_bytes>crate::MAX_USER_GAMEPLAY_BYTES{
        let mut parts=vec![format!("game {game_bytes}B")];
        if !lib_parts.is_empty(){
            let detail=lib_parts.iter().map(|(id,n)|format!("{id}={n}B")).collect::<Vec<_>>().join(", ");
            parts.push(format!("libraries {libs_bytes}B ({detail})"));
        }
        if !behavior_parts.is_empty(){
            let detail=behavior_parts.iter().map(|(name,n)|format!("{name}={n}B")).collect::<Vec<_>>().join(", ");
            parts.push(format!("behaviors {behaviors_bytes}B ({detail})"));
        }
        return Err(format!(
            "gameplay scripts exceed {} KiB user limit ({user_bytes} / {} bytes: {}; engine prelude {prelude_bytes}B excluded)",
            crate::MAX_USER_GAMEPLAY_BYTES/1024,
            crate::MAX_USER_GAMEPLAY_BYTES,
            parts.join(", "),
        ));
    }
    text.push_str(&library_factories(project)?);
    text.push_str("\nfunction loadBehavior(id){\n");
    for(name,module)in &sdk.behaviors{
        text.push_str(&format!("if(id==={name:?}){{\n{}\n}}\n",project.scripts[&module.script]));
    }
    text.push_str("throw new Error('unknown behavior')\n}\nfunction loadGame(){\n");
    text.push_str(game);
    text.push_str("\n}\nreturn {step:runFrame}\n");
    Ok(text)
}
pub(crate) use dispatch::dispatch;
