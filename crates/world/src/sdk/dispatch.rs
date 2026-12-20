use super::*;
use crate::Scratch;

/// A single read barrier shared by the world and every scheduled behavior.
struct Turn<'a>{
    plan:&'a Plan,stage:&'a Stage,tick:u32,seed:u32,
    messages:Map<String,Vec<Envelope>>,due:Map<String,Vec<Timer>>,
    contacts:Map<String,Vec<Value>>,frozen:Value,free:Map<String,Vec<Handle>>,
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
fn selected(actor:&Value,key:&str)->Value{
    let fields=match key{
        "Transform"=>&["translation","rotation","scale"][..],
        "Body"=>&["mass","inertia","inertiaOrientation","centerOfMass","worldCenterOfMass","autoInertia","velocity","angularVelocity","grounded","enabled","support","sleeping","movement","wheels","navigation"],
        "Visual"=>&["clip","seconds","tint","visible","emission","opacity"],
        "Driver"=>&["data"],
        "Animation"=>&["animation","markers","rootDelta"],
        _=>return actor["components"][key].clone(),
    };
    let mut value=json!({});
    for name in fields{if let Some(v)=actor.get(*name){value[*name]=v.clone()}}
    value
}
impl<'a> Turn<'a>{
    fn new(game:&Arcade,stage:&'a Stage,plan:&'a Plan,store:&mut Storage,mut f:Value,tick:u32,seed:u32,reload:bool)->Result<Self>{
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
        for c in game.physics.pending_contacts(){
            for(id,other,sign)in [(&c.a,&c.b,1.),(&c.b,&c.a,-1.)]{
                if let Some(m)=store.members.get(id){
                    let mut hit=json!(c);
                    hit["normal"]=json!(c.normal.map(|x|x*sign));
                    hit["me"]=json!(m.handle);
                    hit["other"]=json!(store.members.get(other).map(|m|&m.handle));
                    hit["otherId"]=json!(other);
                    hit["layer"]=json!(game.physics.body(other).map(|b|b.layer).unwrap_or(1));
                    contacts.entry(id.clone()).or_default().push(hit);
                }
            }
        }
        let mut free=Map::<String,Vec<Handle>>::new();
        for (pool,slots)in &plan.pools{
            for id in slots.iter().filter(|id|!store.members.contains_key(*id)){
                free.entry(pool.clone()).or_default().push(Handle{world:plan.world.clone(),id:id.clone(),generation:store.generations[id]+1})
            }
        }
        let actors=f["actors"].as_object_mut().ok_or("missing actors")?;
        let projection=plan.root_only_view();
        let pose_view=plan.pose_view();
        let sg=plan.config.uses_scene_graph();
        for(id,member)in &store.members{
            if projection.is_some_and(ActorView::empty){break}
            if projection.is_some_and(|v|!v.includes(id)){continue}
            if !actors.contains_key(id)&&stage.actors[id].receive==Some(false)&&member.bindings.is_empty(){continue}
            if let Some(projection)=pose_view{
                // The SDK also includes static actors unless explicitly filtered.
                let a=actors.entry(id).or_insert_with(||projection.pose(&game.poses[id],&stage.actors[id]));
                a["handle"]=json!(member.handle);
                a["tags"]=json!(plan.tags[id]);
                a["layer"]=json!(game.physics.body(id).map(|b|b.layer).unwrap_or(0));
                a["components"]=json!({});
                if sg{
                    a["name"]=json!(stage.hierarchy.names.get(id).map(String::as_str).unwrap_or(id));
                    a["parent"]=json!(stage.hierarchy.parents.get(id).filter(|pid|store.members.contains_key(*pid)));
                    let kids:Vec<&String>=stage.hierarchy.children.get(id).into_iter().flatten().filter(|k|store.members.contains_key(*k)).collect();
                    a["children"]=json!(kids);
                    if let Some(local)=game.locals.get(id){a["local"]=json!(local);}
                }
                continue
            }
            if !actors.contains_key(id){
                let mut v=game.raw_actor(id).ok_or("missing actor")?;
                v["data"]=stage.actors[id].data.clone();
                actors.insert(id.clone(),v);
            }
            let a=actors.get_mut(id).unwrap();
            a["handle"]=json!(member.handle);
            a["tags"]=json!(plan.tags[id]);
            a["layer"]=json!(game.physics.body(id).map(|b|b.layer).unwrap_or(0));
            a["components"]=json!(member.components);
            for (key,name) in [("Light","light"),("Emitter","emitter")]{
                if let Some(info)=a.get(name).cloned(){a["components"][key]=info}
            }
            for k in ["Transform","Driver","Visual","Body","Animation"]{
                if k=="Body"&&game.physics.body(id).is_none(){continue}
                a["components"][k]=selected(a,k)
            }
            if sg{
                a["name"]=json!(stage.hierarchy.names.get(id).map(String::as_str).unwrap_or(id));
                a["parent"]=json!(stage.hierarchy.parents.get(id).filter(|pid|store.members.contains_key(*pid)));
                let kids:Vec<&String>=stage.hierarchy.children.get(id).into_iter().flatten().filter(|k|store.members.contains_key(*k)).collect();
                a["children"]=json!(kids);
                if let Some(local)=game.locals.get(id){
                    a["local"]=json!(local);
                    if let Some(tr)=a["components"].get_mut("Transform"){tr["local"]=json!(local);}
                }
            }
        }
        if sg{f["sceneGraph"]=json!(true);}
        f["free"]=json!(free);
        f["tick"]=json!(tick);
        if crate::json_byte_len(&f)>1_048_576{return Err("SDK actor view exceeds 1 MiB. Filter unobserved drivers".into())}
        Ok(Self{plan,stage,tick,seed,messages,due,contacts,frozen:f,free,remaining:4_000_000,bytes:8*1024*1024})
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
            row["markers"]=self.frozen["actors"][id].get("markers").filter(|v|v.is_array()).cloned().unwrap_or_else(||json!([]));
            row["streams"]=json!(inst.streams);
        }else{
            row["state"]=self.frozen["state"].clone();
            row["streams"]=json!(store.streams);
            row["fromVersion"]=json!(store.version);row["version"]=json!(self.plan.config.version);
        }
        Ok(row)
    }
    fn frame(&mut self,store:&Storage,module:&str,owners:&[String],mode:&str)->Result<Value>{
        let rows=owners.iter().map(|k|self.row(store,k)).collect::<Result<Vec<_>>>()?;
        let mut frame=if module=="world"{
            let view=self.plan.config.actor_view.as_ref();
            if let Some(view)=view.filter(|_|self.plan.pose_view().is_none()){
                let mut base=self.frozen.as_object().ok_or("invalid world frame")?.iter()
                    .filter(|(k,_)|k.as_str()!="actors").map(|(k,v)|(k.clone(),v.clone()))
                    .collect::<serde_json::Map<_,_>>();
                let mut actors=serde_json::Map::new();
                if !view.empty(){
                    for (id,a) in self.frozen["actors"].as_object().ok_or("missing actors")?{
                        if view.includes(id){actors.insert(id.clone(),view.project(a));}
                    }
                }
                base.insert("actors".into(),Value::Object(actors));
                Value::Object(base)
            }else if self.plan.config.behaviors.is_empty(){
                // Only the root runs, so the prepared view can be moved intact.
                self.frozen.take()
            }else{self.frozen.clone()}
        }else{
            let spec=&self.plan.config.behaviors[module];
            let sg=self.plan.config.uses_scene_graph();
            let mut actors=serde_json::Map::new();
            for(id,a)in self.frozen["actors"].as_object().unwrap(){
                let mut view=json!({"handle":a["handle"],"tags":a["tags"],"layer":a["layer"],"components":{}});
                if sg{
                    view["name"]=a["name"].clone();
                    view["parent"]=a["parent"].clone();
                    view["children"]=a["children"].clone();
                }
                for k in &spec.read{
                    if let Some(data)=a["components"].get(k){
                        view["components"][k]=data.clone();
                        if k=="Body"&&!spec.read.contains("Transform")&&let Some(body)=view["components"][k].as_object_mut(){body.remove("navigation");body.remove("worldCenterOfMass");}
                        if k=="Transform"{
                            view["translation"]=a["translation"].clone();
                            if sg && let Some(local)=a.get("local"){view["local"]=local.clone();}
                        }
                    }
                }
                actors.insert(id.clone(),view);
            }
            let mut frame=json!({"module":module,"batch":spec.batch,"hooks":spec.hooks,"free":{}});
            if sg{frame["sceneGraph"]=json!(true);}
            for pool in &spec.spawn{frame["free"][pool]=json!(self.free.get(pool).map_or(&[][..],Vec::as_slice))}
            frame["actors"]=Value::Object(actors);
            for name in ["tick","seat","seed","dt","input","pressed","released","weather"]{frame[name]=self.frozen[name].clone()}
            if let Some(values)=self.frozen.get("soundParameters"){frame["soundParameters"]=values.clone()}
            if let Some(rows)=self.frozen.get("soundCursors"){frame["soundCursors"]=rows.clone()}
            if let Some(rows)=self.frozen.get("joints"){frame["joints"]=rows.clone()}
            frame
        };
        frame["readable"]=if module=="world"{
            self.plan.config.actor_view.as_ref().map(ActorView::readable).unwrap_or_else(||
                json!(BUILTINS.iter().copied().chain(self.plan.config.components.keys().map(String::as_str)).collect::<Vec<_>>()))
        }else{
            json!(self.plan.config.behaviors[module].read)
        };
        frame["mode"]=json!(mode);
        if module=="world"&&self.plan.config.actor_view.as_ref().is_some_and(ActorView::filters_actors)
            && !self.stage.plugins.as_ref().map_err(Clone::clone)?.is_empty(){
            // A fixed, narrow generation lookup only for extension commands
            // by known name. Hidden nonreceivers remain outside the snapshot.
            let slots=store.members.iter().filter(|(id,m)|
                self.stage.actors[*id].receive!=Some(false)||!m.bindings.is_empty())
                .map(|(id,m)|(id,m.handle.generation)).collect::<Map<_,_>>();
            frame["extensionRefs"]=json!({"world":self.plan.world,"slots":slots});
        }
        frame["rows"]=Value::Array(rows);
        Ok(frame)
    }
    fn execute(&mut self,store:&Storage,mode:&str,module:&str,owners:&[String],rules:&mut impl OrderPolicy,temp:&mut Scratch)->Result<Reply>{
        let budget=self.plan.config.behaviors.get(module).map_or(250_000,|b|b.budget);
        self.remaining=self.remaining.checked_sub(budget).ok_or("SDK aggregate instruction reservation exceeded")?;
        let clock=temp.clock.filter(|_|temp.profile.capture||temp.profile.metrics.enabled);
        let time=||clock.map_or(0.,|f|f());
        let before=time();
        let view=self.frame(store,module,owners,mode)?;
        let bytes=crate::json_byte_len(&view);
        self.bytes=self.bytes.checked_sub(bytes).ok_or("SDK per-tick data budget exceeded")?;
        // A retained-byte reading walks the entire reachable graph. Keep it
        // off both the normal play and the browser marker-only paths.
        let heap=temp.profile.capture.then(||rules.retained());
        let start=time();
        scene::begin(self.plan.config.behaviors.get(module),mode,self.plan.config.preserve_f32)?;
        let mut timings=None;
        let result=temp.profile.metrics.measure(module,&view,temp.clock,||match clock{
            Some(now)=>rules.timed_frame(&view,budget,now,&mut timings),
            None=>rules.bounded(&view,budget)
        });
        let (result,queries)=scene::end(result);
        let stop=time();
        if let Some(before_heap)=heap{
            temp.profile.call(profile::Invocation{
                module,budget,elapsed:clock.map(|_|stop-start),host:start-before,timings,
                heap:[before_heap,rules.retained()],bytes,frame:&view,reply:&result,scene:queries,
            });
        }
        else if temp.profile.metrics.enabled&&clock.is_some(){
            temp.profile.metrics.costs(json!({"hostPrepareMs":start-before,"dispatchMs":stop-start,
                "inputBytes":bytes,"instructionBudget":budget,"vm":timings,"scene":queries}));
        }
        let value=result.map_err(|e|{
            let script=self.plan.config.behaviors.get(module).map_or(self.plan.game_script.as_str(),|b|b.script.as_str());
            temp.profile.reject_call(module,script,mode,owners,budget);
            let label=if owners.len()>1{"first owner"}else{"owner"};
            format!("module {module}, script {script}, {mode}, {label} {} ({} rows, budget {budget}): {e}",owners[0],owners.len())
        })?;
        let output:Reply=serde_json::from_value(value).map_err(|e|format!("{module} result: {e}"))?;
        if output.results.len()!=owners.len()||output.results.iter().zip(owners).any(|(r,k)|r.owner!=*k){
            return Err(format!("{module}: bad return ownership"))
        }
        if output.visits>16384||output.matched>output.visits{return Err(format!("{module}: invalid query metering"))}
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
                     !self.contacts.contains_key(id)&&self.frozen["actors"][id]["markers"].as_array().is_none_or(Vec::is_empty))){continue}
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
    let stage=nav.stage.as_deref().ok_or("no scripted stage")?;
    let plan=stage.plan.as_ref().ok_or("missing SDK plan")?;
    let mut store=game.sdk.take().ok_or("missing SDK store")?;
    let mut pass=Turn::new(game,stage,plan,&mut store,frame,tick,seed,reload)?;
    let barrier=scene::Guard::enter(game,&store,nav,tick,seed)?;
    let (mut output,mut rows)=pass.invoke(&store,if reload{"reload"}else{"step"},&Set::new(),rules,temp)?;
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
    validate.apply(rows,reload,&mut temp.profile)?;
    game.sdk=Some(store);
    Ok(output)
}
