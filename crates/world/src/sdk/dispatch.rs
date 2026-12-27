use std::sync::atomic::{AtomicUsize,Ordering::Relaxed};
use super::*;
use crate::rules::Again;
use super::frame::{Bound,Frame,Module,Row};
use crate::Scratch;

/// Minimum pending contact events before parallelizing SDK contact projection.
const SDK_CONTACT_PARALLEL_THRESHOLD: usize = if cfg!(debug_assertions) { 4 } else { 32 };
/// Minimum bound animated actors before parallelizing SDK marker evaluation.
const SDK_MARKER_PARALLEL_THRESHOLD: usize = if cfg!(debug_assertions) { 4 } else { 16 };
/// Minimum behavior batch owners before parallelizing read-only row assembly.
const SDK_ROW_PARALLEL_THRESHOLD: usize = if cfg!(debug_assertions) { 4 } else { 16 };
/// Minimum calls before they go to several threads.
pub(crate) const SDK_CALL_PARALLEL_THRESHOLD: usize = if cfg!(debug_assertions) { 2 } else { 4 };

/// Measures the steps of a dispatch in tests, see `measure_tests.rs`.
#[cfg(test)]
pub(super) use super::tests::measure_tests::lap;
#[cfg(not(test))]
pub(super) fn lap(_:&'static str){}

/// A single read barrier shared by the world and every scheduled behavior.
struct Turn<'a>{
    plan:&'a Plan,stage:&'a Stage,tick:u32,seed:u32,
    messages:Map<String,Vec<Envelope>>,due:Map<String,Vec<Timer>>,
    /// The keys of the timers that still run, by owner.
    timers:Map<String,Vec<String>>,
    contacts:Map<String,Vec<Value>>,frozen:Value,state:crate::Lent<Value>,free:std::sync::Arc<Map<String,Vec<Handle>>>,
    all_visible:world_view::Visible,markers:Map<String,Value>,
    /// The owners that watch actors of which none moves.
    quiet:Set<String>,
    remaining:u32,bytes:usize,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reply{
    pub output:Value,pub results:Vec<Returned>,pub visits:u32,pub matched:u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Returned{
    pub owner:String,pub state:Value,pub commands:Vec<Command>,pub streams:Map<String,u32>,
    /// The state has passed its schema.
    #[serde(skip)]pub checked:bool,
}
/// What a script asks for.
pub(super) enum Command{
    /// New values for fields of an actor. This and the next ones have passed [`commit::prepare`].
    Set{op:&'static str,id:String,fields:serde_json::Map<String,Value>},
    /// The new value of a component that the game declares, or nothing if it goes.
    Data{op:&'static str,id:String,key:String,value:Option<Value>},
    Send{op:&'static str,message:Box<commit::Message>},
    Schedule{slot:String,timer:Timer},
    Other(Value),
}
impl<'de> Deserialize<'de> for Command{
    fn deserialize<D:serde::Deserializer<'de>>(d:D)->std::result::Result<Self,D::Error>{Value::deserialize(d).map(Self::Other)}
}
impl Command{
    /// Its name as JSON.
    pub fn op(&self)->Value{
        match self{
            Self::Set{op,..}|Self::Data{op,..}|Self::Send{op,..}=>json!(op),
            Self::Schedule{..}=>json!("schedule"),
            Self::Other(c)=>c["op"].clone(),
        }
    }
    fn spawn(&self)->Option<&Value>{match self{Self::Other(c) if c["op"]=="spawn"=>Some(c),_=>None}}
}
type Answer=(Result<Value>,scene::Meter,world_view::ReadReport);
/// What a call hands to the VM.
struct Call<'a>{
    module:&'a str,mode:&'a str,
    /// The frame for the tools, if any of them looks.
    view:&'a Value,frame:&'a Frame<'a>,clock:Option<fn()->f64>,watched:bool,
}
/// The answer to a call that ran ahead of its turn.
struct Ahead{
    reply:Reply,bytes:usize,queries:usize,taken:world_view::Taken,
    /// It read what a route search can change.
    mesh:bool,
    seen:Vec<metrics::Seen>,costs:Option<Value>,
}
// For tests: how many calls ran ahead of their turn, and how many of them were made again.
#[cfg(test)]
std::thread_local!{pub(super) static TRIES:std::cell::Cell<[usize;2]>=const{std::cell::Cell::new([0;2])};}
/// The calls of a pass that ran ahead, in their order.
struct Tries{
    crew:std::sync::Arc<crate::rules::Crew>,
    paused:Set<String>,
    made:std::vec::IntoIter<Option<Ahead>>,
    /// The calls of each module, and how many of them must be made again.
    count:Map<String,[usize;2]>,
}
impl Tries{
    /// The answer to the next call, if it ran ahead and holds.
    fn next(&mut self,module:&str,holds:impl FnOnce(&Ahead)->bool)->Option<Ahead>{
        if self.paused.contains(module){return None}
        let made=self.made.next()?.filter(holds);
        let count=self.count.entry(module.into()).or_default();
        let again=usize::from(made.is_none());
        count[0]+=1;count[1]+=again;
        #[cfg(test)]
        TRIES.with(|t|t.set([t.get()[0]+1,t.get()[1]+again]));
        made
    }
}
impl Drop for Tries{
    /// An error costs a VM, and starting one takes as long as many calls.
    fn drop(&mut self){for (module,[calls,again]) in &self.count{if again*8>=*calls{self.crew.pause(module)}}}
}
fn costs(host:f64,elapsed:f64,bytes:usize,budget:u32,vm:Option<crate::rules::ScriptTiming>,scene:scene::Meter)->Value{
    json!({"hostPrepareMs":host,"dispatchMs":elapsed,"inputBytes":bytes,"instructionBudget":budget,"instructions":vm.map(|v|v.steps),"vm":vm,"scene":scene})
}
impl Reply{
    /// Deserializing the script's own values would build all of them again,
    /// so they move past it.
    fn read(mut value:Value)->serde_json::Result<Self>{
        let output=value.get_mut("output").map(Value::take);
        let rows=value.get_mut("results").and_then(Value::as_array_mut).into_iter().flatten().map(|row|{
            let state=row.get_mut("state").map(Value::take);
            let commands=row.get_mut("commands").and_then(Value::as_array_mut);
            (state,commands.into_iter().flatten().map(|c|Command::Other(c.take())).collect::<Vec<_>>())
        }).collect::<Vec<_>>();
        let mut reply:Self=serde_json::from_value(value)?;
        if let Some(v)=output{reply.output=v}
        for (row,(state,commands)) in reply.results.iter_mut().zip(rows){
            if let Some(v)=state{row.state=v}
            row.commands=commands;
        }
        Ok(reply)
    }
}
impl<'a> Turn<'a>{
    fn new(game:&Arcade,stage:&'a Stage,plan:&'a Plan,store:&mut Storage,mut f:Value,tick:u32,seed:u32,reload:bool)->Result<Self>{
        stage.timelines.check()?;
        let mut messages=Map::<String,Vec<Envelope>>::new();
        let mut due=Map::<String,Vec<Timer>>::new();
        if !reload{
            for msg in std::mem::take(&mut store.queue){messages.entry(msg.target.clone()).or_default().push(msg);}
            store.timers.retain(|_,timer|{
                if timer.due>tick{return true}
                due.entry(timer.owner.clone()).or_default().push(timer.clone());
                if timer.interval==0{return false}
                timer.due+=timer.interval;
                true
            });
        }
        let mut timers=Map::<String,Vec<String>>::new();
        for (key,timer) in &store.timers{timers.entry(timer.owner.clone()).or_default().push(key.clone());}
        let mut contacts=Map::<String,Vec<Value>>::new();
        let world_only=plan.config.behaviors.is_empty();
        let pending=if world_only{&[][..]}else{game.physics.pending_contacts()};
        let build_contact=|c:&crate::physics::ContactEvent|->Vec<(String,Value)>{
            let mut out=Vec::with_capacity(2);
            for(id,other,sign)in [(&c.a,&c.b,1.),(&c.b,&c.a,-1.)]{
                // Nobody else is told.
                if let Some(m)=store.members.get(id).filter(|m|!m.bindings.is_empty()){
                    let mut hit=json!(c);
                    hit["normal"]=json!(c.normal.map(|x|x*sign));
                    hit["me"]=json!(m.handle);
                    hit["other"]=json!(store.members.get(other).map(|m|&m.handle));
                    hit["otherId"]=json!(other);
                    hit["layer"]=json!(game.physics.body(other).map(|b|b.layer).unwrap_or(1));
                    out.push((id.clone(),hit));
                }
            }
            out
        };
        if pending.len()>=SDK_CONTACT_PARALLEL_THRESHOLD && crate::parallel::configured_threads()>1 {
            let projected=crate::parallel::par_map_indexed(pending,SDK_CONTACT_PARALLEL_THRESHOLD,|_,c|build_contact(c));
            for pair in projected{
                for (id,hit) in pair{
                    contacts.entry(id).or_default().push(hit);
                }
            }
        }else{
            for c in pending{
                for (id,hit) in build_contact(c){
                    contacts.entry(id).or_default().push(hit);
                }
            }
        }
        let mut free=Map::<String,Vec<Handle>>::new();
        for (pool,slots)in &plan.pools{
            for id in slots.iter().filter(|id|!store.members.contains_key(*id)){
                free.entry(pool.clone()).or_default().push(Handle{world:plan.world.clone(),id:id.clone(),generation:store.generations[id]+1})
            }
        }
        let sg=plan.config.uses_scene_graph();
        let mut all_visible=Vec::new();
        let mut marker_actors:Vec<&str>=Vec::new();
        let mut quiet=Set::new();
        if world_only{
            // No behavior can observe a silent actor or widen the world's view.
            // Most of a large scene may be scenery or a dormant pool.
            let mut members=crate::shared::Along::new(&store.members);
            let view=plan.config.actor_view.as_ref();
            for (id,_) in stage.actors.recipients(){
                if view.is_none_or(|v|v.includes(id))&&members.get(id).is_some(){all_visible.push(id.clone());}
            }
        }else{
            let mut driver_of=stage.actors.along();
            for(id,member)in &store.members{
                let driver=driver_of(id).ok_or_else(||format!("member {id} has no driver"))?;
                for (k,b) in driver.bindings.iter().filter(|(_,b)|!b.watch.is_empty()){
                    if !b.watch.iter().any(|other|stirs(game,other)){quiet.insert(format!("{id}/{k}"));}
                }
                if driver.receive==Some(false)&&member.bindings.is_empty(){continue}
                all_visible.push(id.clone());
                if !member.bindings.is_empty()&&stage.timelines.has_actor(id){
                    marker_actors.push(id.as_str());
                }
            }
        }
        let mut markers=Map::<String,Value>::new();
        if marker_actors.len()>=SDK_MARKER_PARALLEL_THRESHOLD && crate::parallel::configured_threads()>1 {
            for (id,m) in stage.timelines.evaluate_markers_batch(&marker_actors,&game.poses,&game.previous)?{
                markers.insert(id,m);
            }
        }else{
            for id in marker_actors{
                let m=world_view::actor_markers(stage,&game.poses,&game.previous,id)?;
                if m.as_array().is_some_and(|a|!a.is_empty()){
                    markers.insert(id.to_owned(),m);
                }
            }
        }
        if let Some(obj)=f.as_object_mut(){obj.remove("actors");}
        if sg{f["sceneGraph"]=json!(true);}
        if !game.native_states.is_empty(){
            let mut native_plugins=serde_json::Map::new();
            for plugin in stage.native_plugins.iter(){
                let id=plugin.id();
                if !game.native_states.contains(id){continue}
                let mut methods=serde_json::Map::new();
                for m in stage.native_plugins.script_schema(id).into_iter().flat_map(|s|&s.methods){
                    let mode=match m.mode.unwrap_or(crate::plugin::ScriptMethodMode::Query){
                        crate::plugin::ScriptMethodMode::Query=>"query",
                        crate::plugin::ScriptMethodMode::Command=>"command",
                    };
                    methods.insert(m.name.to_string(),json!(mode));
                }
                native_plugins.insert(id.to_string(),Value::Object(methods));
            }
            if !native_plugins.is_empty(){
                f["nativePlugins"]=Value::Object(native_plugins);
            }
        }
        // The world script has always seen the whole list. It is one call in a tick.
        f["free"]=json!(free);
        f["tick"]=json!(tick);
        // A frame without it is for the state that the game has.
        let state=match f.get_mut("state").map(Value::take){None|Some(Value::Null)=>game.state.clone(),Some(state)=>state.into()};
        let remaining=if stage.budgets.simulation.is_unconstrained(){u32::MAX/2}else{4_000_000u32.saturating_mul(stage.budgets.simulation.vm_scale())};
        Ok(Self{plan,stage,tick,seed,messages,due,timers,contacts,frozen:f,state,free:std::sync::Arc::new(free),all_visible:world_view::Visible::new(all_visible),markers,quiet,remaining,bytes:usize::MAX/2})
    }
    fn row<'r>(&'r self,store:&'r Storage,owner:&'r str)->Result<Row<'r>>{
        let key=crate::digest(owner.as_bytes());
        let entropy=crate::sim::mix(u32::from_str_radix(&key[..8],16).unwrap_or(1)^self.seed);
        let row=Row{
            owner,entropy,due:self.due.get(owner).map_or(&[],Vec::as_slice),
            timers:self.timers.get(owner).into_iter().flatten().map(|key|&store.timers[key]).collect(),
            messages:self.messages.get(owner).map_or(&[],Vec::as_slice),results:store.results.get(owner),
            state:&self.state,version:self.plan.config.version,from_version:store.version,streams:&store.streams,bound:None,
        };
        let Some((id,k))=owner.split_once('/') else{return Ok(row)};
        let inst=store.instance(owner).ok_or("invalid bound behavior")?;
        let binding=&self.stage.actors[id].bindings[k];
        let module=&self.plan.config.behaviors[&binding.module];
        Ok(Row{state:&inst.state,version:module.version,from_version:inst.version,streams:&inst.streams,bound:Some(Bound{
            level:module.read.contains("Level").then(||&self.frozen["level"]),
            npc:self.frozen["npc"]["agents"].get(id).filter(|_|module.read.contains("Npc")),
            me:&store.members[id].handle,id,binding:k,
            params:module.params.value(&format!("{owner}.params"),&binding.params)?,
            started:inst.started,active:inst.active,enabled:inst.enabled,
            scheduled:self.tick.saturating_sub(1)%module.interval==0&&!self.quiet.contains(owner),
            contacts:self.contacts.get(id).map_or(&[],Vec::as_slice),markers:self.markers.get(id),
        }),..row})
    }
    fn scope(&self,module:&str)->world_view::WorldScope{
        let sg=self.plan.config.uses_scene_graph();
        if module=="world"{
            let view=self.plan.config.actor_view.as_ref();
            let visible=match view{
                Some(v) if v.empty()=>Default::default(),
                Some(_) if self.plan.config.behaviors.is_empty()=>self.all_visible.clone(),
                Some(v)=>world_view::Visible::new(self.all_visible.iter().filter(|id|v.includes(id)).cloned().collect()),
                None=>self.all_visible.clone(),
            };
            let readable=match view{
                Some(v)=>v.readable_set(),
                None=>BUILTINS.iter().map(|s|(*s).to_owned()).chain(self.plan.config.components.keys().cloned()).collect(),
            };
            let mode=match view{
                Some(v)=>world_view::ActorMode::Projected(v.clone()),
                None=>world_view::ActorMode::Full,
            };
            world_view::WorldScope{
                active:true,is_world:true,scene_graph:sg,mode,readable,
                visible,visits:0,matched:0,read_bytes:0,byte_budget:self.bytes,busy:false,fault:None,slots:Default::default(),
            }
        }else{
            let spec=&self.plan.config.behaviors[module];
            world_view::WorldScope{
                active:true,is_world:false,scene_graph:sg,mode:world_view::ActorMode::Behavior,
                readable:spec.read.clone(),visible:self.all_visible.clone(),visits:0,matched:0,read_bytes:0,
                byte_budget:self.bytes,busy:false,fault:None,
                slots:world_view::Slots{module:if spec.spawn.is_empty(){String::new()}else{module.into()},free:self.free.clone(),taken:Default::default()},
            }
        }
    }
    fn frame<'r>(&'r self,store:&'r Storage,module:&'r str,owners:&'r [String],mode:&'r str)->Result<Frame<'r>>{
        // Read-phase row assembly is pure over immutable `&Turn` and `&Storage`;
        // parallelize large batched behavior frames and commit in exact owner order.
        let rows=if owners.len()>=SDK_ROW_PARALLEL_THRESHOLD && crate::parallel::configured_threads()>1 {
            crate::parallel::par_try_map_indexed(owners,SDK_ROW_PARALLEL_THRESHOLD,|i,_|self.row(store,&owners[i]))?
        }else{
            owners.iter().map(|k|self.row(store,k)).collect::<Result<Vec<_>>>()?
        };
        if module=="world"{
            let mut shared=self.frozen.as_object().into_iter().flatten().map(|(k,v)|(k.as_str(),v)).collect::<Vec<_>>();
            // It stands in the row. The last field takes its place, so scripts see the order they always have.
            if let Some(at)=shared.iter().position(|(k,_)|*k=="state"){shared.swap_remove(at);}
            if self.plan.config.actor_view.as_ref().is_some_and(|v|!v.joints()){shared.retain(|(k,_)|*k!="joints");}
            return Ok(Frame{module:None,shared,plugins:Default::default(),mode,rows,state:Some(&self.state)})
        }
        let spec=&self.plan.config.behaviors[module];
        let view=|name|self.frozen.get(name).map(|v|(name,v));
        let mut shared=Vec::with_capacity(12);
        shared.extend(view("sceneGraph"));
        shared.extend(["tick","seat","seed","dt","input","pressed","released","weather"].map(|name|(name,&self.frozen[name])));
        shared.extend(["soundParameters","soundCursors","joints","subtick","sequenceState","sequenceEvents"].into_iter().filter_map(view));
        let plugins=self.frozen.get("nativePlugins").and_then(Value::as_object).into_iter().flatten()
            .filter(|(k,_)|spec.plugins.contains(*k)).map(|(k,v)|(k.clone(),v.clone())).collect();
        Ok(Frame{module:Some(Module{name:module,batch:spec.batch,hooks:&spec.hooks,pooled:!spec.spawn.is_empty()}),shared,plugins,mode,rows,state:None})
    }
    /// One entry into the VM, with what the script may see of the scene and the world.
    fn enter(&self,call:&Call<'_>,steps:u32,rules:&mut impl OrderPolicy,seen:&mut Vec<metrics::Seen>)->Result<(Answer,Option<crate::rules::ScriptTiming>)>{
        let mut scope=self.scope(call.module);
        scope.byte_budget=self.bytes;
        lap("scope");
        scene::begin(self.plan.config.behaviors.get(call.module),call.mode,self.plan.config.preserve_f32,scope)?;
        lap("begin");
        let mut timings=None;
        let result=match call.clock.filter(|_|call.watched){
            Some(now)=>{
                let (result,saw)=metrics::Metrics::watch(call.module,call.view,now,||rules.call(call.frame,steps,call.clock,&mut timings));
                seen.push(saw);
                result
            }
            None=>rules.call(call.frame,steps,call.clock,&mut timings),
        };
        #[cfg(test)]
        super::tests::measure_tests::vm(timings);
        lap("vm");
        let answer=scene::end(result);
        lap("end");
        Ok((answer,timings))
    }
    /// Make a call again as often as it stops for a library that this VM has not loaded, or for the
    /// room that others take in it. Nothing of the attempts before counts, so the call does the
    /// same in any VM.
    fn settle(&self,call:&Call<'_>,budget:u32,rules:&mut impl OrderPolicy,seen:&mut Vec<metrics::Seen>)->Result<(Answer,Option<crate::rules::ScriptTiming>)>{
        let used=scene::used()?;
        let (before,mut needed)=(seen.len(),vec![]);
        loop{
            let mut answer=self.enter(call,budget,rules,seen)?;
            let Some(again)=rules.again()else{return Ok(answer)};
            scene::rewind(&used)?;
            seen.truncate(before);
            let afresh=match again{Again::Load(name)=>{needed.push(name);false}Again::Afresh=>true};
            if let Err(e)=rules.load(&needed,self.loading_steps(),afresh){
                answer.0.0=Err(e);
                return Ok(answer)
            }
        }
    }
    /// What the world script may spend in a step.
    fn world_budget(&self)->u32{
        // It grows with the project's budgets, as it does without the SDK.
        250_000u32.saturating_mul(self.stage.budgets.simulation.vm_scale())
    }
    /// How many steps a library may take to load. It does not matter which script asks for it, since
    /// the others find it loaded. The largest budget of the game is allowed, because an endless loop
    /// may take that long anyway, and some more for games with small budgets.
    fn loading_steps(&self)->u32{
        self.plan.config.behaviors.values().map(|b|b.budget).fold(self.world_budget(),u32::max).saturating_add(300_000)
    }
    fn execute(&mut self,store:&Storage,mode:&str,module:&str,owners:&[String],rules:&mut impl OrderPolicy,temp:&mut Scratch)->Result<Reply>{
        let budget=self.plan.config.behaviors.get(module).map_or_else(||self.world_budget(),|b|b.budget);
        self.remaining=self.remaining.checked_sub(budget).ok_or("SDK aggregate instruction reservation exceeded")?;
        let clock=temp.clock.filter(|_|temp.profile.capture||temp.profile.metrics.enabled);
        let time=||clock.map_or(0.,|f|f());
        let before=time();
        lap("between calls");
        let frame=self.frame(store,module,owners,mode)?;
        lap("frame");
        let view=if temp.profile.capture||temp.profile.metrics.enabled{frame.json()?}else{Value::Null};
        // A retained-byte reading walks the entire reachable graph. Keep it
        // off both the normal play and the browser marker-only paths.
        let heap=temp.profile.capture.then(||rules.retained());
        let start=time();
        lap("frame for tools");
        let mut seen=vec![];
        let call=Call{module,mode,view:&view,frame:&frame,clock,watched:temp.profile.metrics.enabled};
        let ((result,queries,reads),timings)=self.settle(&call,budget,rules,&mut seen)?;
        for saw in seen{temp.profile.metrics.add(saw)}
        self.bytes=self.bytes.saturating_sub(reads.read_bytes);
        let stop=time();
        let total_in_bytes=if view.is_null(){0}else{crate::json_byte_len(&view)}+reads.read_bytes;
        if let Some(before_heap)=heap{
            temp.profile.call(profile::Invocation{
                module,budget,elapsed:clock.map(|_|stop-start),host:start-before,timings,
                heap:[before_heap,rules.retained()],bytes:total_in_bytes,frame:&view,reply:&result,scene:queries,
            });
        }
        else if temp.profile.metrics.enabled&&clock.is_some(){
            temp.profile.metrics.costs(costs(start-before,stop-start,total_in_bytes,budget,timings,queries));
        }
        lap("profile");
        let value=result.map_err(|e|{
            let script=self.plan.config.behaviors.get(module).map_or(self.plan.game_script.as_str(),|b|b.script.as_str());
            temp.profile.reject_call(module,script,mode,owners,budget);
            let label=if owners.len()>1{"first owner"}else{"owner"};
            format!("module {module}, script {script}, {mode}, {label} {} ({} rows, budget {budget}): {e}",owners[0],owners.len())
        })?;
        let mut output=Reply::read(value).map_err(|e|format!("{module} result: {e}"))?;
        lap("read reply");
        self.fits(module,owners,&output)?;
        // The tools show a refused command as the script made it.
        if !temp.profile.capture{for row in &mut output.results{commit::prepare(store,self.plan,self.stage,module,self.tick,row)}}
        self.reserve(&output)?;
        Ok(output)
    }
    /// A call gets the free actors that no call before it has spawned, so take
    /// those that it did from the tick's list before the next one.
    /// The live store and actor view change only in the commit phase.
    fn reserve(&mut self,output:&Reply)->Result<()>{
        for row in &output.results {
            for cmd in row.commands.iter().filter_map(Command::spawn) {
                let pool=cmd["pool"].as_str().ok_or("expected a pool")?;
                let h:Handle=serde_json::from_value(cmd["target"].clone()).map_err(|_|"invalid spawn reference")?;
                let available=std::sync::Arc::make_mut(&mut self.free).get_mut(pool).ok_or_else(||format!("pool_exhausted {pool}"))?;
                let index=available.iter().position(|slot|slot==&h)
                    .ok_or_else(||format!("unavailable pool slot {}",h.id))?;
                available.remove(index);
            }
        }
        Ok(())
    }
    /// Make a call on this thread's VM ahead of its turn. Nothing comes back if it failed or needs
    /// its turn, and then the call is made again in order. `failed` is the first call that did.
    fn attempt(&self,store:&Storage,mode:&str,&(at,module,owners):&(usize,&str,&[String]),hand:&mut crate::rules::Hand,failed:&AtomicUsize,clock:Option<fn()->f64>)->Option<Ahead>{
        // The tick ends there. Without this, many endless loops would all use up their budgets.
        if at>failed.load(Relaxed){return None}
        let budget=self.plan.config.behaviors[module].budget;
        let time=||clock.map_or(0.,|f|f());
        let before=time();
        let frame=self.frame(store,module,owners,mode).ok()?;
        let view=if clock.is_some(){frame.json().ok()?}else{Value::Null};
        let start=time();
        let queries=scene::used().ok()?.0[0];
        let mut seen=vec![];
        let call=Call{module,mode,view:&view,frame:&frame,clock,watched:clock.is_some()};
        let answer=self.settle(&call,budget,hand,&mut seen);
        let turn=scene::turn().ok()?;
        if !turn.early&&answer.as_ref().is_ok_and(|a|a.0.0.is_err()){failed.fetch_min(at,Relaxed);}
        let ((result,meter,reads),timings)=answer.ok()?;
        let costs=clock.map(|_|costs(start-before,time()-start,crate::json_byte_len(&view)+reads.read_bytes,budget,timings,meter));
        let mut reply=Reply::read(result.ok()?).ok()?;
        self.fits(module,owners,&reply).ok()?;
        for row in &mut reply.results{
            commit::check_state(self.plan,self.stage,module,row).ok()?;
            commit::prepare(store,self.plan,self.stage,module,self.tick,row);
        }
        Some(Ahead{reply,bytes:reads.read_bytes,taken:reads.taken,queries:scene::used().ok()?.0[0]-queries,mesh:turn.mesh.get(),seen,costs})
    }
    fn fits(&self,module:&str,owners:&[String],output:&Reply)->Result<()>{
        if output.results.len()!=owners.len()||output.results.iter().zip(owners).any(|(r,k)|r.owner!=*k){
            return Err(format!("{module}: bad return ownership"))
        }
        if output.visits>crate::sdk::world_view::MAX_VISITS||output.matched>output.visits{return Err(format!("{module}: invalid query metering"))}
        Ok(())
    }
    /// All calls to behaviors read the state from before the tick, so they can run ahead of their turn
    /// on several threads. What they did then counts in the order of one thread.
    fn run_ahead(&self,store:&Storage,mode:&str,calls:&[(&str,&[String])],rules:&mut impl OrderPolicy,temp:&Scratch)->Result<Option<Tries>>{
        let many=|n|crate::parallel::worker_count(n,SDK_CALL_PARALLEL_THRESHOLD)>1;
        // A full profile weighs the one VM before and after each call.
        if temp.profile.capture||!many(calls.len()){return Ok(None)}
        let Some(crew)=rules.lend()else{return Ok(None)};
        let paused=crew.paused();
        let tried=calls.iter().filter(|(name,_)|!paused.contains(*name)).enumerate().map(|(at,(name,owners))|(at,*name,*owners)).collect::<Vec<_>>();
        let failed=AtomicUsize::new(usize::MAX);
        let made=if many(tried.len()){
            let clock=temp.clock.filter(|_|temp.profile.metrics.enabled);
            let frozen=scene::frozen()?;
            // Only what comes after this can change what they read.
            scene::turn()?;
            crate::parallel::par_map_seated(&tried,SDK_CALL_PARALLEL_THRESHOLD,||(scene::Seat::take(&frozen),crew.hand()),
                |(_,hand),call|self.attempt(store,mode,call,hand,&failed,clock))
        }else{vec![]};
        rules.reclaim()?;
        Ok(Some(Tries{crew,paused,made:made.into_iter(),count:Map::new()}))
    }
    /// Count a call that ran ahead as if it was made now.
    fn accept(&mut self,module:&str,made:Ahead,rules:&mut impl OrderPolicy,temp:&mut Scratch)->Result<Reply>{
        self.remaining=self.remaining.checked_sub(self.plan.config.behaviors[module].budget).ok_or("SDK aggregate instruction reservation exceeded")?;
        self.bytes=self.bytes.saturating_sub(made.bytes);
        rules.credit();
        scene::add_queries(made.queries)?;
        for saw in made.seen{temp.profile.metrics.add(saw)}
        if let Some(costs)=made.costs{temp.profile.metrics.costs(costs)}
        self.reserve(&made.reply)?;
        Ok(made.reply)
    }
    /// Whether a call that ran ahead would do the same in its turn: it got the same free actors, and
    /// no route search came before it that changed what it read.
    fn holds(&self,made:&Ahead)->bool{
        if made.mesh&&scene::searched(){return false}
        if made.taken.listed{return false}
        let mut used=Map::<&str,usize>::new();
        let same=made.reply.results.iter().flat_map(|row|&row.commands).filter_map(Command::spawn).all(|cmd|{
            let Some(pool)=cmd["pool"].as_str()else{return false};
            let n=used.entry(pool).or_default();
            *n+=1;
            self.free.get(pool).and_then(|slots|slots.get(*n-1)).is_some_and(|slot|json!(slot)==cmd["target"])
        });
        // A script can get an actor and then have no room for the command that spawns it.
        same&&used.into_iter().eq(made.taken.count.iter().map(|(pool,n)|(pool.as_str(),*n)))
    }
    fn invoke(&mut self,store:&Storage,mode:&str,targets:&Set<String>,rules:&mut impl OrderPolicy,temp:&mut Scratch)->Result<(Value,Vec<Returned>)>{
        let mut out=json!({});let mut replies=vec![];
        if mode!="destroy"{
            let reply=self.execute(store,mode,"world",&["world".into()],rules,temp)?;
            out=reply.output;replies.extend(reply.results);
        }
        if self.plan.config.behaviors.is_empty(){return Ok((out,replies))}
        let mut by_module=Map::<(i16,&str),Vec<String>>::new();
        for(id,m)in &store.members{
            if mode=="destroy"&&!targets.contains(id){continue}
            for (k,b) in &m.bindings{
                let owner=format!("{id}/{k}");
                let spec=&self.plan.config.behaviors[&b.module];
                let told=self.frozen.get("sequenceEvents").is_some()&&(spec.hooks.is_empty()||spec.hooks.contains("onSequence"));
                let decision=spec.read.contains("Npc") && self.frozen["npc"]["agents"][id]["decide"]==true &&
                    (spec.hooks.is_empty()||spec.hooks.contains("onDecide")||spec.hooks.contains("onDecideBatch"));
                if mode=="step"&&b.started&&b.enabled==b.active&&
                    (!b.enabled||(!decision&&!told&&(self.tick.saturating_sub(1)%spec.interval!=0||self.quiet.contains(&owner))&&!self.messages.contains_key(&owner)&&!self.due.contains_key(&owner)&&
                     !self.contacts.contains_key(id)&&!self.markers.contains_key(id))){continue}
                by_module.entry((spec.priority,&b.module)).or_default().push(owner);
            }
        }
        let mut calls=vec![];
        for ((_,name),owners) in &by_module{
            let size=if self.plan.config.behaviors[*name].batch{BATCH}else{1};
            calls.extend(owners.chunks(size).map(|group|(*name,group)));
        }
        let mut tries=self.run_ahead(store,mode,&calls,rules,temp)?;
        for (name,group) in calls{
            let made=tries.as_mut().and_then(|t|t.next(name,|made|self.holds(made)));
            let result=match made{
                Some(made)=>self.accept(name,made,rules,temp)?,
                None=>self.execute(store,mode,name,group,rules,temp)?,
            };
            if result.output!=json!({}){return Err("behavior cannot replace global step output".into())}
            replies.extend(result.results);
        }
        Ok((out,replies))
    }
}
/// Whether an actor moves: its body does, or something put it elsewhere in the last tick.
fn stirs(game:&Arcade,id:&str)->bool{
    game.physics.pose(id).is_some_and(|b|b.enabled&&!b.sleeping&&(b.velocity!=[0.;3]||b.angular_velocity!=[0.;3]))||
        match (game.poses.get(id),game.previous.get(id)){
            (Some(now),Some(old))=>(now.translation,now.rotation,now.scale)!=(old.translation,old.rotation,old.scale),
            (now,old)=>now.is_some()!=old.is_some(),
        }
}
/// The most owners in one call.
pub(super) const BATCH:usize=128;
/// How many calls a tick makes if all behaviors run.
pub(crate) fn calls(store:&Storage,config:&Config)->usize{
    let mut owners=Map::<&str,usize>::new();
    for b in store.members.values().flat_map(|m|m.bindings.values()){*owners.entry(b.module.as_str()).or_default()+=1}
    owners.iter().map(|(name,n)|if config.behaviors.get(*name).is_some_and(|b|b.batch){n.div_ceil(BATCH)}else{*n}).sum()
}
pub(crate) fn dispatch(game:&mut Arcade,frame:Value,nav:&Navigation,tick:u32,seed:u32,rules:&mut impl OrderPolicy,temp:&mut Scratch,step:&mut Step,reload:bool,prepared:Option<&mut Map<String,crate::arcade::Change>>)->Result<Value>{
    lap("before");
    let stage=nav.stage.as_deref().ok_or("no scripted stage")?;
    let plan=stage.plan.as_ref().ok_or("missing SDK plan")?;
    let mut store=game.sdk.take().ok_or("missing SDK store")?;
    let mut pass=Turn::new(game,stage,plan,&mut store,frame,tick,seed,reload)?;
    let barrier=scene::Guard::enter(game,&store,nav,tick,seed)?;
    if prepared.is_some()&&!reload&&plan.config.behaviors.is_empty()&&!temp.profile.capture&&!temp.profile.metrics.enabled{
        scene::with_current(|s|{s.reservation.direct=true;Ok(())})?;
    }
    lap("prepare");
    let (mut output,mut rows)=pass.invoke(&store,if reload{"reload"}else{"step"},&Set::new(),rules,temp)?;
    lap("between calls");
    let destroyed=commit::destroyed(&store,stage,&rows)?;
    if !destroyed.is_empty(){
        let (_,finalizers)=pass.invoke(&store,"destroy",&destroyed,rules,temp)?;
        for mut row in finalizers{
            if row.commands.iter().any(|c|!matches!(c.op().as_str(),Some("sound"|"event"|"send"|"emit"|"sendUp"|"sendDown"))){return Err("retirement accepts only final events, messages or cues".into())}
            let Some(origin)=rows.iter_mut().find(|r|r.owner==row.owner)else{rows.push(row);continue};
            origin.commands.append(&mut row.commands);
        }
    }
    drop(pass);
    let mut reservation=barrier.finish()?;
    // The SDK may merge commands with actor fields. Only requests leave all
    // of them alone. On every other path give commit the original objects.
    let mut typed=None;
    if let Some(packed)=reservation.actor_rows.take(){
        let requests=rows.iter().flat_map(|r|&r.commands).all(|c|matches!(c,Command::Other(v) if v["op"]=="request"));
        output["actors"]=match prepared.filter(|_|requests).and_then(|into|packed.direct().map(|(ids,changes)|(ids,changes,into))){
            Some((ids,changes,into))=>{typed=Some((changes,into));ids}
            None=>packed.json(),
        };
    }
    let mut validate=commit::Changeset::new(&mut store,game,nav,plan,stage,step,tick,seed,&mut output,reservation)?;
    lap("prepare commit");
    validate.apply(rows,reload,&mut temp.profile)?;
    // Membership and pool checks above saw all ids in the original order.
    // Only after successful validation does the typed map take their place.
    if let Some((changes,into))=typed{
        output["actors"]=json!({});
        *into=changes;
    }
    lap("commit");
    game.sdk=Some(store);
    Ok(output)
}
