use super::*;
use crate::Scratch;

/// Minimum pending contact events before parallelizing SDK contact projection.
const SDK_CONTACT_PARALLEL_THRESHOLD: usize = if cfg!(debug_assertions) { 4 } else { 32 };
/// Minimum bound animated actors before parallelizing SDK marker evaluation.
const SDK_MARKER_PARALLEL_THRESHOLD: usize = if cfg!(debug_assertions) { 4 } else { 16 };
/// Minimum behavior batch owners before parallelizing read-only row assembly.
const SDK_ROW_PARALLEL_THRESHOLD: usize = if cfg!(debug_assertions) { 4 } else { 16 };

/// Measures the steps of a dispatch in tests, see `measure_tests.rs`.
#[cfg(test)]
use super::tests::measure_tests::lap;
#[cfg(not(test))]
fn lap(_:&'static str){}

/// A single read barrier shared by the world and every scheduled behavior.
struct Turn<'a>{
    plan:&'a Plan,stage:&'a Stage,tick:u32,seed:u32,
    messages:Map<String,Vec<Envelope>>,due:Map<String,Vec<Timer>>,
    contacts:Map<String,Vec<Value>>,frozen:Value,free:Map<String,Vec<Handle>>,
    all_visible:world_view::Visible,markers:Map<String,Value>,
    remaining:u32,bytes:usize,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reply{
    pub output:Value,pub results:Vec<Row>,pub visits:u32,pub matched:u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Row{
    pub owner:String,pub state:Value,pub commands:Vec<Value>,pub streams:Map<String,u32>,
}
impl Reply{
    /// Deserializing the script's own values would build all of them again,
    /// so they move past it.
    fn read(mut value:Value)->serde_json::Result<Self>{
        let output=value.get_mut("output").map(Value::take);
        let rows=value.get_mut("results").and_then(Value::as_array_mut).into_iter().flatten().map(|row|{
            let state=row.get_mut("state").map(Value::take);
            let commands=row.get_mut("commands").and_then(Value::as_array_mut);
            (state,commands.into_iter().flatten().map(Value::take).collect::<Vec<_>>())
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
        let mut contacts=Map::<String,Vec<Value>>::new();
        let pending=game.physics.pending_contacts();
        let build_contact=|c:&crate::physics::ContactEvent|->Vec<(String,Value)>{
            let mut out=Vec::with_capacity(2);
            for(id,other,sign)in [(&c.a,&c.b,1.),(&c.b,&c.a,-1.)]{
                if let Some(m)=store.members.get(id){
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
        let mut all_visible=Vec::with_capacity(store.members.len());
        let mut marker_actors:Vec<&str>=Vec::new();
        let mut drivers=crate::shared::Along::new(&stage.actors);
        for(id,member)in &store.members{
            let driver=drivers.get(id).ok_or_else(||format!("member {id} has no driver"))?;
            if driver.receive==Some(false)&&member.bindings.is_empty(){continue}
            all_visible.push(id.clone());
            if !member.bindings.is_empty()&&stage.timelines.has_actor(id){
                marker_actors.push(id.as_str());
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
                let schema=plugin.script_schema();
                let mut methods=serde_json::Map::new();
                for m in &schema.methods{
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
        f["free"]=json!(free);
        f["tick"]=json!(tick);
        let remaining=if stage.budgets.simulation.is_unconstrained(){u32::MAX/2}else{4_000_000u32.saturating_mul(stage.budgets.simulation.vm_scale())};
        Ok(Self{plan,stage,tick,seed,messages,due,contacts,frozen:f,free,all_visible:world_view::Visible::new(all_visible),markers,remaining,bytes:usize::MAX/2})
    }
    fn row(&self,store:&Storage,owner:&str)->Result<Value>{
        let timers=store.timers.values().filter(|t|t.owner==owner).collect::<Vec<_>>();
        let key=crate::digest(owner.as_bytes());
        let entropy=crate::sim::mix(u32::from_str_radix(&key[..8],16).unwrap_or(1)^self.seed);
        let mut row=json!({
            "owner":owner,"entropy":entropy,"due":self.due.get(owner).map_or(&[][..],Vec::as_slice),
            "timers":timers,"messages":self.messages.get(owner).map_or(&[][..],Vec::as_slice),
            "results":store.results.get(owner).cloned().unwrap_or_else(||json!({}))
        });
        if let Some((id,k))=owner.split_once('/'){
            let inst=store.instance(owner).ok_or("invalid bound behavior")?;
            let binding=&self.stage.actors[id].bindings[k];
            let module=&self.plan.config.behaviors[&binding.module];
            if module.read.contains("Level"){row["level"]=self.frozen["level"].clone();}
            if module.read.contains("Npc") && let Some(view)=self.frozen["npc"]["agents"].get(id){row["npc"]=view.clone();}
            row["me"]=json!(store.members[id].handle);
            row["id"]=json!(id);row["binding"]=json!(k);
            row["params"]=module.params.value(&format!("{owner}.params"),&binding.params)?;
            row["state"]=inst.state.clone();
            row["version"]=json!(module.version);
            row["fromVersion"]=json!(inst.version);
            row["started"]=json!(inst.started);row["active"]=json!(inst.active);
            row["enabled"]=json!(inst.enabled);row["scheduled"]=json!(self.tick.saturating_sub(1)%module.interval==0);
            row["contacts"]=json!(self.contacts.get(id).map_or(&[][..],Vec::as_slice));
            row["markers"]=self.markers.get(id).cloned().unwrap_or_else(||json!([]));
            row["streams"]=json!(inst.streams);
        }else{
            row["state"]=Value::Null;
            row["streams"]=json!(store.streams);
            row["fromVersion"]=json!(store.version);row["version"]=json!(self.plan.config.version);
        }
        Ok(row)
    }
    fn scope(&self,module:&str)->world_view::WorldScope{
        let sg=self.plan.config.uses_scene_graph();
        if module=="world"{
            let view=self.plan.config.actor_view.as_ref();
            let visible=match view{
                Some(v) if v.empty()=>Default::default(),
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
                visible,visits:0,matched:0,read_bytes:0,byte_budget:self.bytes,busy:false,fault:None,
            }
        }else{
            let spec=&self.plan.config.behaviors[module];
            world_view::WorldScope{
                active:true,is_world:false,scene_graph:sg,mode:world_view::ActorMode::Behavior,
                readable:spec.read.clone(),visible:self.all_visible.clone(),visits:0,matched:0,read_bytes:0,
                byte_budget:self.bytes,busy:false,fault:None,
            }
        }
    }
    fn frame(&mut self,store:&Storage,module:&str,owners:&[String],mode:&str)->Result<Value>{
        let (mut frame,rows)=if module=="world"{
            let mut f=if self.plan.config.behaviors.is_empty(){
                // Only the root runs, so the prepared view can be moved intact.
                self.frozen.take()
            }else{self.frozen.clone()};
            let world_state=f.as_object_mut().and_then(|o|o.remove("state")).unwrap_or(Value::Null);
            let mut rows=Vec::with_capacity(owners.len());
            let mut state_slot=Some(world_state);
            for k in owners{
                let mut r=self.row(store,k)?;
                if !k.contains('/'){
                    r["state"]=state_slot.take().unwrap_or_else(||self.frozen["state"].clone());
                }
                rows.push(r);
            }
            (f,rows)
        }else{
            // Read-phase row assembly is pure over immutable `&Turn` and `&Storage`;
            // parallelize large batched behavior frames and commit in exact owner order.
            let rows=if owners.len()>=SDK_ROW_PARALLEL_THRESHOLD && crate::parallel::configured_threads()>1 {
                crate::parallel::par_try_map_indexed(owners,SDK_ROW_PARALLEL_THRESHOLD,|_,k|self.row(store,k))?
            }else{
                owners.iter().map(|k|self.row(store,k)).collect::<Result<Vec<_>>>()?
            };
            let spec=&self.plan.config.behaviors[module];
            let sg=self.plan.config.uses_scene_graph();
            let mut frame=json!({"module":module,"batch":spec.batch,"hooks":spec.hooks,"free":{}});
            if sg{frame["sceneGraph"]=json!(true);}
            for pool in &spec.spawn{frame["free"][pool]=json!(self.free.get(pool).map_or(&[][..],Vec::as_slice))}
            for name in ["tick","seat","seed","dt","input","pressed","released","weather"]{frame[name]=self.frozen[name].clone()}
            if let Some(values)=self.frozen.get("soundParameters"){frame["soundParameters"]=values.clone()}
            if let Some(rows)=self.frozen.get("soundCursors"){frame["soundCursors"]=rows.clone()}
            if let Some(rows)=self.frozen.get("joints"){frame["joints"]=rows.clone()}
            if let Some(rows)=self.frozen.get("nativePlugins") && !spec.plugins.is_empty(){
                let filtered:serde_json::Map<String,Value>=rows
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(k,_)|spec.plugins.contains(*k))
                    .map(|(k,v)|(k.clone(),v.clone()))
                    .collect();
                if !filtered.is_empty(){frame["nativePlugins"]=Value::Object(filtered);}
            }
            (frame,rows)
        };
        frame["mode"]=json!(mode);
        frame["rows"]=Value::Array(rows);
        Ok(frame)
    }
    /// One entry into the VM, with what the script may see of the scene and the world.
    #[allow(clippy::too_many_arguments)]
    fn call(&self,module:&str,mode:&str,view:&Value,steps:u32,mut scope:world_view::WorldScope,rules:&mut impl OrderPolicy,temp:&mut Scratch,timings:&mut Option<crate::rules::ScriptTiming>)->Result<(Result<Value>,scene::Meter,world_view::ReadReport)>{
        scope.byte_budget=self.bytes;
        scene::begin(self.plan.config.behaviors.get(module),mode,self.plan.config.preserve_f32,scope)?;
        lap("begin");
        let clock=temp.clock.filter(|_|temp.profile.capture||temp.profile.metrics.enabled);
        let result=temp.profile.metrics.measure(module,view,temp.clock,||match clock{
            Some(now)=>rules.timed_frame(view,steps,now,timings),
            None=>rules.bounded(view,steps)
        });
        #[cfg(test)]
        super::tests::measure_tests::vm(*timings);
        lap("vm");
        let answer=scene::end(result);
        lap("end");
        Ok(answer)
    }
    fn execute(&mut self,store:&Storage,mode:&str,module:&str,owners:&[String],rules:&mut impl OrderPolicy,temp:&mut Scratch)->Result<Reply>{
        // The world script grows with the project's budgets, as it does without the SDK.
        let world_budget=250_000u32.saturating_mul(self.stage.budgets.simulation.vm_scale());
        let budget=self.plan.config.behaviors.get(module).map_or(world_budget,|b|b.budget);
        self.remaining=self.remaining.checked_sub(budget).ok_or("SDK aggregate instruction reservation exceeded")?;
        let clock=temp.clock.filter(|_|temp.profile.capture||temp.profile.metrics.enabled);
        let time=||clock.map_or(0.,|f|f());
        let before=time();
        lap("between calls");
        let world_scope=self.scope(module);
        lap("scope");
        let view=self.frame(store,module,owners,mode)?;
        lap("frame");
        let bytes=crate::json_byte_len(&view);
        self.bytes=self.bytes.checked_sub(bytes).ok_or("SDK per-tick data budget exceeded")?;
        // A retained-byte reading walks the entire reachable graph. Keep it
        // off both the normal play and the browser marker-only paths.
        let heap=temp.profile.capture.then(||rules.retained());
        let start=time();
        lap("frame size");
        let mut timings=None;
        let used=scene::used()?;
        let mut answer=self.call(module,mode,&view,budget,world_scope,rules,temp,&mut timings)?;
        // The first call to use a library loads it, and a seek starts a new VM, so the same
        // call may need more steps in a replay. Only what it needs with its libraries loaded
        // counts: load them with a call that has steps to spare, then make the call again.
        // A call with a larger budget than that is not repeated. An endless loop in it already
        // takes long to stop, and its budget has room for a table.
        if answer.0.is_err()&&budget<=crate::rules::LOADING_STEPS&&!self.plan.config.libraries.is_empty()&&rules.renew()?{
            scene::rewind(&used)?;
            let loaded=self.call(module,mode,&view,budget.saturating_add(crate::rules::LOADING_STEPS),self.scope(module),rules,temp,&mut timings)?;
            scene::rewind(&used)?;
            if loaded.0.is_ok(){answer=self.call(module,mode,&view,budget,self.scope(module),rules,temp,&mut timings)?;}
        }
        let (result,queries,reads)=answer;
        self.bytes=self.bytes.saturating_sub(reads.read_bytes);
        let total_in_bytes=bytes+reads.read_bytes;
        let stop=time();
        if let Some(before_heap)=heap{
            temp.profile.call(profile::Invocation{
                module,budget,elapsed:clock.map(|_|stop-start),host:start-before,timings,
                heap:[before_heap,rules.retained()],bytes:total_in_bytes,frame:&view,reply:&result,scene:queries,
            });
        }
        else if temp.profile.metrics.enabled&&clock.is_some(){
            temp.profile.metrics.costs(json!({"hostPrepareMs":start-before,"dispatchMs":stop-start,
                "inputBytes":total_in_bytes,"instructionBudget":budget,"vm":timings,"scene":queries}));
        }
        lap("profile");
        let value=result.map_err(|e|{
            let script=self.plan.config.behaviors.get(module).map_or(self.plan.game_script.as_str(),|b|b.script.as_str());
            temp.profile.reject_call(module,script,mode,owners,budget);
            let label=if owners.len()>1{"first owner"}else{"owner"};
            format!("module {module}, script {script}, {mode}, {label} {} ({} rows, budget {budget}): {e}",owners[0],owners.len())
        })?;
        let output=Reply::read(value).map_err(|e|format!("{module} result: {e}"))?;
        lap("read reply");
        if output.results.len()!=owners.len()||output.results.iter().zip(owners).any(|(r,k)|r.owner!=*k){
            return Err(format!("{module}: bad return ownership"))
        }
        if output.visits>crate::sdk::world_view::MAX_VISITS||output.matched>output.visits{return Err(format!("{module}: invalid query metering"))}
        // Each invocation receives its own copy of the frozen view. Reserve
        // returned handles from a tick-local list before the next call.
        // The live store and actor view change only in the commit phase.
        for row in &output.results {
            for cmd in row.commands.iter().filter(|v|v["op"]=="spawn") {
                let pool=cmd["pool"].as_str().ok_or("expected a pool")?;
                let h:Handle=serde_json::from_value(cmd["target"].clone()).map_err(|_|"invalid spawn reference")?;
                let available=self.free.get_mut(pool).ok_or_else(||format!("pool_exhausted {pool}"))?;
                let index=available.iter().position(|slot|slot==&h)
                    .ok_or_else(||format!("unavailable pool slot {}",h.id))?;
                available.remove(index);
            }
        }
        Ok(output)
    }
    fn invoke(&mut self,store:&Storage,mode:&str,targets:&Set<String>,rules:&mut impl OrderPolicy,temp:&mut Scratch)->Result<(Value,Vec<Row>)>{
        let mut out=json!({});let mut replies=vec![];
        if mode!="destroy"{
            let reply=self.execute(store,mode,"world",&["world".into()],rules,temp)?;
            out=reply.output;replies.extend(reply.results);
        }
        let mut by_module=Map::<(i16,&str),Vec<String>>::new();
        for(id,m)in &store.members{
            if mode=="destroy"&&!targets.contains(id){continue}
            for (k,b) in &m.bindings{
                let owner=format!("{id}/{k}");
                let spec=&self.plan.config.behaviors[&b.module];
                let decision=spec.read.contains("Npc") && self.frozen["npc"]["agents"][id]["decide"]==true &&
                    (spec.hooks.is_empty()||spec.hooks.contains("onDecide")||spec.hooks.contains("onDecideBatch"));
                if mode=="step"&&b.started&&b.enabled==b.active&&
                    (!b.enabled||(!decision&&self.tick.saturating_sub(1)%spec.interval!=0&&!self.messages.contains_key(&owner)&&!self.due.contains_key(&owner)&&
                     !self.contacts.contains_key(id)&&!self.markers.contains_key(id))){continue}
                by_module.entry((spec.priority,&b.module)).or_default().push(owner);
            }
        }
        for ((_,name),owners) in by_module{
            let size=if self.plan.config.behaviors[name].batch{128}else{1};
            for group in owners.chunks(size){
                let result=self.execute(store,mode,name,group,rules,temp)?;
                if result.output!=json!({}){return Err("behavior cannot replace global step output".into())}
                replies.extend(result.results);
            }
        }
        Ok((out,replies))
    }
}
pub(crate) fn dispatch(game:&mut Arcade,frame:Value,nav:&Navigation,tick:u32,seed:u32,rules:&mut impl OrderPolicy,temp:&mut Scratch,step:&mut Step,reload:bool)->Result<Value>{
    lap("before");
    let stage=nav.stage.as_deref().ok_or("no scripted stage")?;
    let plan=stage.plan.as_ref().ok_or("missing SDK plan")?;
    let mut store=game.sdk.take().ok_or("missing SDK store")?;
    let mut pass=Turn::new(game,stage,plan,&mut store,frame,tick,seed,reload)?;
    let barrier=scene::Guard::enter(game,&store,nav,tick,seed)?;
    lap("prepare");
    let (mut output,mut rows)=pass.invoke(&store,if reload{"reload"}else{"step"},&Set::new(),rules,temp)?;
    lap("between calls");
    let destroyed=commit::destroyed(&store,stage,&rows)?;
    if !destroyed.is_empty(){
        let (_,finalizers)=pass.invoke(&store,"destroy",&destroyed,rules,temp)?;
        for mut row in finalizers{
            if row.commands.iter().any(|c|!matches!(c["op"].as_str(),Some("sound"|"event"|"send"|"emit"|"sendUp"|"sendDown"))){return Err("retirement accepts only final events, messages or cues".into())}
            let Some(origin)=rows.iter_mut().find(|r|r.owner==row.owner)else{rows.push(row);continue};
            origin.commands.append(&mut row.commands);
        }
    }
    drop(pass);
    let reservation=barrier.finish()?;
    let mut validate=commit::Changeset::new(&mut store,game,nav,plan,stage,step,tick,seed,&mut output,reservation)?;
    lap("prepare commit");
    validate.apply(rows,reload,&mut temp.profile)?;
    lap("commit");
    game.sdk=Some(store);
    Ok(output)
}
