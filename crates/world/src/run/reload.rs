//! Trusted module epochs. A recording contains project revision IDs and digests,
//! never bytecode. Only the project host can resolve a historical revision.
use super::*;
use std::sync::Arc;
#[derive(Clone,Copy,Debug,Default,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="camelCase")]
pub enum PoseMode{
    #[default]
    Preserve,
    Authored,
    BakeSettled,
}
impl PoseMode{
    pub fn parse(s:&str)->Result<Self>{
        match s{
            ""|"preserve"=>Ok(Self::Preserve),
            "authored"=>Ok(Self::Authored),
            "bakeSettled"|"bake_settled"=>Ok(Self::BakeSettled),
            _=>Err(format!("unknown poseMode {s:?}, expected preserve, authored or bakeSettled")),
        }
    }
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct Epoch{
    pub tick:u32,pub from:String,pub to:String,pub source:String,pub target:String,
    pub before:String,pub after:String,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub kind:Option<String>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub pose_mode:Option<PoseMode>,
}
#[derive(Clone)]
pub(super) struct Edition{
    template:Arc<Project>,nav:Navigation,code:Arc<Vec<u8>>,simulation:String,
}
#[derive(Clone)]
pub(super) struct Transition{
    pub(super) epoch:Epoch,previous:Edition,next:Edition,
}
/// A parameter value that a scene swap at `tick` could not carry over.
#[derive(Clone)]
pub(super) struct Parted{tick:u32,value:Value}
/// The entities whose place the project has changed, by their own `Transform` or by that of what
/// they hang on.
fn moved(old:&Project,new:&Project)->std::collections::BTreeSet<String>{
    let place=|e:&crate::Entity|(e.parent.clone(),e.components.transform.clone());
    let own:std::collections::BTreeSet<&str>=new.scene.entities.iter()
        .filter(|e|old.by_id(&e.id).is_some_and(|o|place(o)!=place(e))).map(|e|e.id.as_str()).collect();
    if own.is_empty(){return Default::default()}
    new.scene.entities.iter().filter(|e|std::iter::successors(Some(*e),|e|new.by_id(e.parent.as_deref()?))
        .take(new.scene.entities.len()).any(|e|own.contains(e.id.as_str()))).map(|e|e.id.clone()).collect()
}
fn topology(p:&Project)->String{
    let actors:Vec<_>=p.scene.entities.iter().filter_map(|e|{
        let c=&e.components;
        if c.body.is_none()&&c.driver.is_none()&&c.collider.is_none(){return None}
        let bindings=c.driver.as_ref().map(|d|(&d.pool,d.bindings.iter().map(|(k,b)|(k,&b.module)).collect::<Vec<_>>()));
        Some((&e.id,&e.parent,&c.transform,&c.body,&c.collider,bindings))
    }).collect();
    let base=fingerprint(&(&p.game.id,&p.game.scene,&p.game.terrain,p.game.environment.water_y,p.game.play.as_ref().map(|c|(&c.physics,&c.levels)),p.game.tick_limit,actors,crate::levels::layout_signature(p)));
    if !p.game.plugin_configs.is_empty(){fingerprint(&(base,"plugin-configs.v1",&p.game.plugin_configs))}else{base}
}
impl Run{
    fn edition(&self)->Edition{Edition{template:self.template.clone(),nav:self.nav.clone(),code:Arc::new(self.code.clone()),simulation:self.simulation.clone()}}
    fn use_edition(&mut self,e:&Edition,rules:Rules){
        self.loading=None;self.template=e.template.clone();self.nav=e.nav.clone();self.code=(*e.code).clone();self.simulation=e.simulation.clone();self.rules=rules;
    }
    pub(super) fn rewind_rules(&mut self,tick:Option<u32>)->Result<()>{
        self.parted.retain(|_,p|tick.is_some_and(|t|p.tick<=t));
        if self.transitions.is_empty(){self.rules=Rules::new(&self.code)?;return Ok(())}
        self.applied=self.transitions.partition_point(|e|tick.is_some_and(|t|e.epoch.tick<=t));
        let e=if self.applied==0{&self.transitions[0].previous}else{&self.transitions[self.applied-1].next};
        let e=e.clone();self.use_edition(&e,Rules::new(e.code.as_slice())?);Ok(())
    }
    fn try_edition(&self,e:&Edition)->Result<(State,Rules)>{
        if topology(&self.template)!=topology(&e.template){return Err("restart_required: changed physical or binding topology".into())}
        let override_nav=super::level_runtime::matching_navigation(&e.template,&self.state,&e.nav)?;
        let nav=override_nav.as_ref().unwrap_or(&e.nav);
        let mut state=self.state.clone();
        let mut rules=Rules::new(e.code.as_slice())?;
        let Some(game)=&mut state.play else{return Err("restart_required: only SDK modules can migrate".into())};
        let Some(store)=game.sdk.as_mut()else{return Err("restart_required: declare play.sdk for code reload".into())};
        let stage=nav.stage.as_ref().ok_or("no active play stage")?;
        let plan=stage.plan.as_ref().ok_or("restart_required: removed SDK")?;
        if plan.config.version<store.version{return Err("state schema version regression".into())}
        for (id,m) in &mut store.members{
            for (name,v)in &mut m.components{
                let schema=plan.config.components.get(name).ok_or_else(||format!("{id}.{name}: removed component"))?;
                schema.check(&format!("{id}.{name}"),v)?;
            }
            for (k,b)in &m.bindings{
                if plan.config.behaviors[&b.module].version<b.version{return Err(format!("{id}/{k}: version regression"))}
            }
        }
        for message in &mut store.queue{
            plan.config.events.get(&message.name).ok_or_else(||format!("pending event {} was removed",message.name))?.check(&message.name,&mut message.data)?;
        }
        let mut frame=game.frame(stage,state.tick,state.seed,&game.controls)?;
        frame["seat"]=serde_json::json!(state.player);
        let reply=sdk::dispatch(game,frame,nav,state.tick,state.seed,&mut rules,&mut Scratch::default(),&mut Step::default(),true,None)?;
        game.state=reply["state"].clone().into();
        state.invariant()?;
        Ok((state,rules))
    }
/// Atomically replace a running module at the current committed tick.
    pub fn reload(&mut self,next:&Run,from:&str,to:&str)->Result<Epoch>{
        if !self.interventions().is_empty(){return Err("restore a clean snapshot before reloading code".into())}
        if self.transitions.len()>=4096{return Err("at most 4096 code epochs per run".into())}
        let next=next.edition();
        let (state,rules)=self.try_edition(&next)?;
        let epoch=Epoch{tick:self.state.tick,from:from.into(),to:to.into(),source:self.simulation.clone(),
            target:next.simulation.clone(),before:self.state.digest(),after:state.digest(),kind:None,pose_mode:None};
        self.transitions.truncate(self.applied);
        let tr=Transition{epoch:epoch.clone(),previous:self.edition(),next};
        self.accept(&tr,state,rules);self.sync_level()?;
        self.transitions.push(tr);
        self.cache.retain(|s|s.state.tick<epoch.tick);
        self.horizon=self.state.tick;
        Ok(epoch)
    }
    /// Make an immutable module revision available to a later restore. Supplying
    /// any other project for an epoch fails before executing its rules.
    pub fn trust_epoch(&mut self,epoch:Epoch,next:&Run)->Result<()>{
        let source=self.transitions.last().map_or(&self.simulation,|t|&t.epoch.target);
        if self.state.tick!=0||self.transitions.len()>=4096||*source!=epoch.source||next.simulation!=epoch.target||
           self.transitions.last().is_some_and(|t|t.epoch.tick>epoch.tick)||epoch.tick>self.initial.limit{
            return Err("wrong module for recording epoch".into())
        }
        let previous=self.transitions.last().map_or_else(||self.edition(),|t|t.next.clone());
        let next=next.edition();
        self.transitions.push(Transition{epoch,previous,next});
        Ok(())
    }
    /// A player starting a new game keeps its current edition. Do not schedule
    /// old development edits against a different seed or different inputs.
    pub fn restart(&mut self, seed: u32, seat: u8) -> Result<()> {
        if self.transitions.is_empty() && self.edits.is_empty() {
            return self.reset(seed, seat);
        }
        let mut fresh = self.fork_empty()?;
        fresh.transitions.clear();
        fresh.edits.clear();
        fresh.instrument(self.temp.profile.metrics.enabled);
        fresh.reset(seed, seat)?;
        *self = fresh;
        Ok(())
    }
    /// A checkpoint taken before a live edit is an exact prefix of the
    /// locally trusted timeline. Reconstruct on a private cursor so a failed
    /// load never truncates a valid development recording.
    pub fn restore_known(&mut self, r: &Recording) -> Result<()> {
        match self.before_epochs(r)? {
            Some(mut previous) => {
                previous.restore(r)?;
                *self = previous;
                Ok(())
            }
            None => self.restore(r),
        }
    }
    /// A run at its start that has made only those live edits that `r` knows, if this one made more.
    pub(super) fn before_epochs(&self, r: &Recording) -> Result<Option<Self>> {
        if r.epochs.len() >= self.transitions.len() {
            return Ok(None);
        }
        if !self
            .transitions
            .iter()
            .zip(&r.epochs)
            .all(|(t, epoch)| t.epoch == *epoch)
        {
            return Err("incompatible_recording".into());
        }
        let mut previous = self.fork_empty()?;
        previous.rewind_rules(None)?;
        previous.transitions.truncate(r.epochs.len());
        previous.instrument(self.temp.profile.metrics.enabled);
        Ok(Some(previous))
    }
    fn try_program_edition(&self,e:&Edition)->Result<(State,Rules)>{
        if topology(&self.template)!=topology(&e.template){
            return Err("restart_required: changed physical or binding topology".into())
        }
        if self.state.play.as_ref().and_then(|p|p.sdk.as_ref()).is_some(){
            return self.try_edition(e);
        }
        let mut rules=Rules::new(e.code.as_slice())?;
        rules.preflight()?;
        let state=self.state.clone();
        state.invariant()?;
        Ok((state,rules))
    }

    fn apply_scene_edition(&self,next_project:&Project,pose_mode:PoseMode)->Result<(Arc<Project>,Navigation,State,State,Vec<Value>)>{
        next_project.validate()?;
        if self.template.game.id!=next_project.game.id
            || self.template.game.scene!=next_project.game.scene
            || self.template.game.play.is_some()!=next_project.game.play.is_some()
        {
            return Err("restart_required: game identity, scene ID or mode changed".into());
        }
        let baked_ops=self.settled_pose_ops();
        let mut effective=next_project.clone();
        if pose_mode==PoseMode::BakeSettled{
            let own=crate::arcade::scene_graph_actor_ids(&effective);
            let mut settled=self.settled_poses();
            for entity in &mut effective.scene.entities{
                if own.contains(&entity.id) && let Some(at)=settled.remove(&entity.id){entity.components.transform=at}
            }
        }
        let effective=Arc::new(effective);
        let opening=crate::levels::Opening::new(&effective,None,self.native_plugins.clone())?;
        let (fresh_initial,next_nav)=(opening.state(self.initial.seed,self.initial.player)?,opening.nav);
        let mut candidate=self.state.clone();
        if let (Some(cur_play),Some(fresh_play))=(candidate.play.as_mut(),fresh_initial.play.as_ref()){
            if effective.game.environment!=self.template.game.environment{
                cur_play.weather=fresh_play.weather.clone();
            }
            let mut next_physics=fresh_play.physics.clone();
            // Baking only writes down where things are, so they stay as they are.
            let moved=if pose_mode==PoseMode::BakeSettled{Default::default()}else{moved(&self.template,&effective)};
            if pose_mode!=PoseMode::Authored{
                for (id,old_pose) in cur_play.physics.poses(){
                    // What somebody has moved starts anew where the project has it now.
                    if let Some(body)=next_physics.body(id)
                        && body.kind!=crate::BodyKind::Static && !moved.contains(id)
                    {
                        let _=next_physics.inherit_motion(id,old_pose,old_pose.translation,old_pose.rotation,false);
                    }
                }
            }
            cur_play.physics=next_physics;
            let mut next_poses=BTreeMap::new();
            let mut next_prev=BTreeMap::new();
            for (id,fresh_pose) in &fresh_play.poses{
                let old_authored=self.template.by_id(id);
                let new_authored=effective.by_id(id);
                let moved=moved.contains(id);
                let pose=match (pose_mode,cur_play.poses.get(id)){
                    (PoseMode::Authored,_)|(_,None)=>fresh_pose.clone(),
                    (PoseMode::Preserve|PoseMode::BakeSettled,Some(cur))=>{
                        let mut merged=cur.clone();
                        if moved{
                            merged.translation=fresh_pose.translation;
                            merged.rotation=fresh_pose.rotation;
                            merged.scale=fresh_pose.scale;
                        }
                        if old_authored.map(|e|&e.components.light)!=new_authored.map(|e|&e.components.light){
                            merged.light=fresh_pose.light.clone();
                        }
                        if old_authored.map(|e|&e.components.emitter)!=new_authored.map(|e|&e.components.emitter){
                            merged.emitter=fresh_pose.emitter.clone();
                        }
                        if old_authored.map(|e|&e.components.prop)!=new_authored.map(|e|&e.components.prop)
                            || old_authored.map(|e|&e.components.visual)!=new_authored.map(|e|&e.components.visual)
                        {
                            merged.tint=fresh_pose.tint;
                            merged.sort_offset=fresh_pose.sort_offset;
                            merged.roughness=fresh_pose.roughness;
                            merged.metallic=fresh_pose.metallic;
                            merged.wetness=fresh_pose.wetness;
                            merged.wetness_direct=fresh_pose.wetness_direct;
                            merged.layer_blend=fresh_pose.layer_blend;
                            merged.layer_blend_offset=fresh_pose.layer_blend_offset;
                        }
                        merged
                    }
                };
                let prev=if pose_mode==PoseMode::Authored || moved{
                    pose.clone()
                }else{
                    cur_play.previous.get(id).cloned().unwrap_or_else(||pose.clone())
                };
                next_poses.insert(id.clone(),pose);
                next_prev.insert(id.clone(),prev);
            }
            if let Some(stage)=next_nav.stage.as_deref(){
                cur_play.params=cur_play.params.carried(&stage.param_specs,fresh_play.params.clone());
            }
            for (id,local) in &fresh_play.locals{
                if pose_mode==PoseMode::Authored || moved.contains(id) || !cur_play.locals.contains_key(id){cur_play.locals.insert(id.clone(),local.clone());}
            }
            cur_play.locals.retain(|id,_|fresh_play.locals.contains_key(id));
            cur_play.poses=next_poses.into();
            cur_play.previous=next_prev.into();
            if effective.game.gpu!=self.template.game.gpu{
                if let Some(gpu)=&effective.game.gpu{
                    let m_ids:std::collections::BTreeSet<&str>=gpu.materials.iter().map(|m|m.id.as_str()).collect();
                    let p_ids:std::collections::BTreeSet<&str>=gpu.passes.iter().map(|p|p.id.as_str()).collect();
                    cur_play.material_params.retain(|k,_|m_ids.contains(k.as_str()));
                    cur_play.previous_material_params.retain(|k,_|m_ids.contains(k.as_str()));
                    cur_play.pass_params.retain(|k,_|p_ids.contains(k.as_str()));
                    cur_play.previous_pass_params.retain(|k,_|p_ids.contains(k.as_str()));
                }else{
                    cur_play.material_params.clear();
                    cur_play.previous_material_params.clear();
                    cur_play.pass_params.clear();
                    cur_play.previous_pass_params.clear();
                }
            }
            if effective.materials!=self.template.materials
                || effective.material_instances!=self.template.material_instances
                || effective.assets!=self.template.assets
            {
                let surface_assets:std::collections::BTreeSet<&str>=effective.assets.iter()
                    .filter(|(_,a)|a.format=="surface")
                    .map(|(k,_)|k.as_str())
                    .collect();
                let prune=|map:&mut BTreeMap<String,BTreeMap<String,crate::materials::ParamValue>>|{
                    map.retain(|mat_id,params|{
                        let Some(resolved)=crate::materials::resolve(&effective,mat_id) else{
                            return false;
                        };
                        params.retain(|pname,val|{
                            let Some(spec)=resolved.master.params.get(pname) else{
                                return false;
                            };
                            if val.validate_as(spec.kind,spec.min,spec.max).is_err(){
                                return false;
                            }
                            if spec.kind==crate::materials::ParamKind::Surface
                                && let crate::materials::ParamValue::Text(s)=val
                                && !s.is_empty()
                                && !surface_assets.contains(s.as_str())
                            {
                                return false;
                            }
                            true
                        });
                        !params.is_empty()
                    });
                };
                prune(&mut cur_play.named_material_params);
                prune(&mut cur_play.previous_named_material_params);
            }
            if let (Some(cur_sdk),Some(fresh_sdk))=(cur_play.sdk.as_mut(),fresh_play.sdk.as_ref()){
                cur_sdk.members.retain(|id,_|fresh_sdk.members.contains_key(id));
                for (id,member) in &fresh_sdk.members{
                    cur_sdk.members.entry(id.clone()).or_insert_with(||member.clone());
                }
                for (id,&generation) in &fresh_sdk.generations{
                    cur_sdk.generations.entry(id.clone()).or_insert(generation);
                }
            }
        }
        candidate.invariant()?;
        Ok((effective,next_nav,fresh_initial,candidate,baked_ops))
    }

    /// `scene.patch` operations that write down where the actors have come to rest.
    pub fn settled_pose_ops(&self)->Vec<Value>{
        let settled=self.settled_poses();
        self.template.scene.entities.iter().filter_map(|e|Some(json!({
            "op":"component.set","entity":e.id,"component":"Transform","value":settled.get(&e.id)?
        }))).collect()
    }
    /// The `Transform` that the project needs so that each actor starts where it is now, for those
    /// that are somewhere else. One with a parent counts from where that one is by then, and one
    /// without from the ground.
    fn settled_poses(&self)->BTreeMap<String,crate::Transform>{
        let mut out=BTreeMap::new();
        let Some(host)=self.state.play.as_ref() else{return out};
        // Shared scenery of a streamed world has a pose too, but nothing there to settle.
        let own=crate::arcade::scene_graph_actor_ids(&self.template);
        let live=|e:&crate::Entity|own.contains(&e.id).then(||{
            let pose=host.poses.get(&e.id);
            let scale=pose.map_or(e.components.transform.scale,|p|p.scale);
            host.physics.pose(&e.id).map(|b|(b.translation,b.rotation,scale)).or_else(||pose.map(|p|(p.translation,p.rotation,scale)))
        }).flatten();
        let place=|(translation,rotation,scale):([f32;3],[f32;4],[f32;3])|crate::arcade::Presentation{translation,rotation,scale,..Default::default()};
        let terrain=self.template.game.terrain();
        for entity in &self.template.scene.entities{
            let Some((mut translation,rotation,scale))=live(entity) else{continue};
            let mut above=vec![];
            let mut parent=entity.parent.as_deref().and_then(|id|self.template.by_id(id));
            while let Some(e)=parent.filter(|_|above.len()<self.template.scene.entities.len()){
                above.push(e);
                parent=e.parent.as_deref().and_then(|id|self.template.by_id(id));
            }
            // From the top down, each where it is now, or where the project has it on what it hangs on.
            let up=above.into_iter().rev().fold(None,|up,e|Some(place(live(e).unwrap_or_else(||{
                let at=&e.components.transform;
                match &up{
                    Some(up)=>crate::arcade::compose_world_pose(up,at),
                    None=>{let [x,y,z]=at.translation;([x,y+terrain.height(x,z),z],at.rotation,at.scale)}
                }
            }))));
            let now=match &up{
                Some(up)=>crate::arcade::world_to_local_transform(up,translation,rotation,scale),
                None=>{translation[1]-=terrain.height(translation[0],translation[2]);crate::Transform{translation,rotation,scale}}
            };
            let was=&entity.components.transform;
            let far=|a:[f32;3],b:[f32;3],by:f32|a.iter().zip(b).any(|(a,b)|(a-b).abs()>by);
            let [a,b]=[now.rotation,was.rotation].map(|q|glam::Quat::from_array(q).normalize());
            // Bodies sink into what they lie on by less than this.
            if far(now.translation,was.translation,2e-3)||a.dot(b).abs()<1.-1e-6||far(now.scale,was.scale,1e-4){
                out.insert(entity.id.clone(),now);
            }
        }
        out
    }

    /// Atomically hot-swap gameplay bytecode (`orders.psbc`) at the current committed tick
    /// for both SDK and standard scripted `game.play` scenes. Leaves `self` untouched on error.
    pub fn reload_program(&mut self,next_project:&Project,next_code:&[u8],from:&str,to:&str)->Result<Epoch>{
        if self.transitions.len()>=4096{return Err("at most 4096 live epochs per run".into())}
        next_project.validate()?;
        let next_sim=Self::identity(next_project,next_code);
        let next_nav=self.nav.clone();
        let next=Edition{
            template:Arc::new(next_project.clone()),
            nav:next_nav,
            code:Arc::new(next_code.to_vec()),
            simulation:next_sim,
        };
        let (state,rules)=self.try_program_edition(&next)?;
        let epoch=Epoch{
            tick:self.state.tick,from:from.into(),to:to.into(),
            source:self.simulation.clone(),target:next.simulation.clone(),
            before:self.state.digest(),after:state.digest(),
            kind:Some("program".into()),pose_mode:None,
        };
        self.transitions.truncate(self.applied);
        let tr=Transition{epoch:epoch.clone(),previous:self.edition(),next};
        self.accept(&tr,state,rules);
        self.sync_level()?;
        self.transitions.push(tr);
        self.cache.retain(|s|s.state.tick<epoch.tick);
        self.horizon=self.state.tick;
        Ok(epoch)
    }

    /// Atomically hot-swap authored scene entities, props, lights, materials and environment
    /// at the current committed tick while respecting `pose_mode`. Leaves `self` untouched on error.
    pub fn swap_scene(&mut self,next_project:&Project,from:&str,to:&str,pose_mode:PoseMode)->Result<(Epoch,Vec<Value>)>{
        if self.transitions.len()>=4096{return Err("at most 4096 live epochs per run".into())}
        let (effective,next_nav,fresh_initial,candidate,baked_ops)=self.apply_scene_edition(next_project,pose_mode)?;
        let next_sim=Self::identity(&effective,&self.code);
        let rules=Rules::new(&self.code)?;
        let next=Edition{
            template:effective,
            nav:next_nav,
            code:Arc::new(self.code.clone()),
            simulation:next_sim,
        };
        let epoch=Epoch{
            tick:self.state.tick,from:from.into(),to:to.into(),
            source:self.simulation.clone(),target:next.simulation.clone(),
            before:self.state.digest(),after:candidate.digest(),
            kind:Some("scene".into()),pose_mode:Some(pose_mode),
        };
        self.transitions.truncate(self.applied);
        let tr=Transition{epoch:epoch.clone(),previous:self.edition(),next};
        self.accept(&tr,candidate,rules);
        self.initial=fresh_initial;
        self.drop_undeclared();
        self.sync_level()?;
        self.transitions.push(tr);
        self.cache.retain(|s|s.state.tick<epoch.tick);
        self.horizon=self.state.tick;
        self.bring_back();
        Ok((epoch,baked_ops))
    }

    /// Parameter writes and triggers wait for the next tick. Drop the ones the
    /// new build would refuse, which would stop the game at that tick. Each
    /// command keeps its place, because its id counts the ones before it.
    fn drop_undeclared(&mut self){
        let Some(stage)=self.nav.stage.as_deref() else{return};
        let host=crate::params::ParamSource::Host;
        let (tick,parted)=(self.state.tick,&mut self.parted);
        for command in self.inputs.after(tick){
            if let Some(map)=command.input.get_mut("params").and_then(Value::as_object_mut){
                map.retain(|k,v|{
                    let fits=stage.param_specs.get(k).is_some_and(|s|s.allows(host)&&s.parse_value(k,v).is_ok());
                    if !fits{parted.insert(k.clone(),Parted{tick,value:v.clone()});}
                    fits
                });
            }
            if let Some(list)=command.input.get_mut("triggers").and_then(Value::as_array_mut){
                list.retain(|item|crate::params::parse_trigger_item(item).is_ok_and(|(name,_)|
                    stage.trigger_specs.get(name).is_some_and(|s|s.allows(host))));
            }
        }
    }

    /// Remember the parameter values that `next` has no place for.
    fn part(&mut self,next:&State){
        let default=crate::params::ParamSource::Default;
        let (Some(old),Some(new))=(&self.state.play,&next.play) else{return};
        for (name,entry) in old.params.values.iter().filter(|(_,e)|e.source!=default){
            if new.params.values.get(name).is_none_or(|e|e.source==default){
                self.parted.insert(name.clone(),Parted{tick:next.tick,value:entry.value.to_json()});
            }
        }
    }
    /// Set parameters again that an earlier swap took away and this build
    /// declares, unless they have been set since. These are ordinary host
    /// writes for the next tick, so a recording holds them and replays alike.
    fn bring_back(&mut self){
        let default=crate::params::ParamSource::Default;
        for (name,parted) in self.parted.clone(){
            let row=&self.describe_params(None)["params"][&name];
            if row["source"]==json!(default)&&row.get("pending").is_none(){
                // A value that this build refuses as well keeps waiting.
                let _=self.set_param(&name,parted.value);
            }
        }
    }

    fn accept(&mut self,t:&Transition,state:State,rules:Rules){
        self.part(&state);
        self.use_edition(&t.next,rules);
        let kind=if t.epoch.kind.as_deref()==Some("scene"){"scene.swapped"}
            else{"module.reloaded"};
        self.events.push(Event::new(state.tick,kind,&json!(t.epoch).to_string()));
        self.state=state;self.applied+=1;self.paused_error=None;
    }
    pub(super) fn cross_epoch(&mut self)->Result<()>{
        while let Some(t)=self.transitions.get(self.applied).filter(|t|t.epoch.tick==self.state.tick).cloned(){
            if self.state.digest()!=t.epoch.before||self.simulation!=t.epoch.source{return Err("pre-migration state mismatch".into())}
            let (state,rules)=if t.epoch.kind.as_deref()==Some("scene"){
                let mode=t.epoch.pose_mode.unwrap_or(PoseMode::Preserve);
                let (_,_,_,candidate,_)=self.apply_scene_edition(&t.next.template,mode)?;
                (candidate,Rules::new(t.next.code.as_slice())?)
            }else if t.epoch.kind.as_deref()==Some("program"){
                self.try_program_edition(&t.next)?
            }else{self.try_edition(&t.next)?};
            if state.digest()!=t.epoch.after{return Err("post-migration state mismatch".into())}
            self.accept(&t,state,rules);self.sync_level()?;
        }
        Ok(())
    }
    pub fn epochs(&self)->Vec<Epoch>{self.transitions.iter().map(|t|t.epoch.clone()).collect()}
    pub fn revision_at<'a>(&'a self,fallback:&'a str)->&'a str{
        match self.transitions.first(){None=>fallback,Some(first)if self.applied==0=>&first.epoch.from,Some(_)=>&self.transitions[self.applied-1].epoch.to}
    }
}

#[cfg(all(test, feature = "compiler"))]
mod live_swap_tests {
    use super::*;

    fn test_project(script: &str) -> Project {
        let mut p = crate::fixtures::example();
        p.kits.clear();
        p.game.requirements.clear();
        p.game.terrain = Some(crate::Terrain::default());
        p.game.play = Some(crate::Play::default());
        p.scene = serde_json::from_value(json!({
            "schema": 1,
            "scene": p.game.scene,
            "entities": [
                {"id":"camera","name":"Cam","components":{"Transform":{"translation":[0,5,10]},"Camera":{"target":[0,0,0],"fov":50}}},
                {"id":"crate","name":"Crate","components":{"Transform":{"translation":[0,2,0]},"Prop":{"kind":"box","tint":"#aa3333","size":[1,1,1]},"Driver":{}}},
                {"id":"pillar","name":"Pillar","components":{"Transform":{"translation":[3,0,0]},"Prop":{"kind":"box","tint":"#cccccc","size":[1,2,1]}}}
            ]
        })).unwrap();
        p.scripts.insert(p.game.rules.clone(), script.into());
        p
    }

    #[test]
    fn scene_swap_pose_modes_and_program_reload_preserve_invariants() {
        let s1 = "return { step(f) { return { state: { v: 1, t: f.tick }, actors: { crate: { translation: [f.tick * 0.25, 2, 0] } } } } }";
        let p1 = test_project(s1);
        let c1 = crate::cook_rules(s1).unwrap();
        let mut run = Run::new(&p1, &c1, p1.game.seed, 0).unwrap();
        run.advance(4).unwrap();
        assert_eq!(run.state.tick, 4);
        let mid_x = run.state.play.as_ref().unwrap().poses["crate"].translation[0];
        assert!((mid_x - 1.0).abs() < 1e-4, "expected crate moved to x=1.0, got {mid_x}");

        // 1. SceneSwap with PoseMode::Preserve updates prop color while keeping mid-run pose of crate.
        let mut p2 = p1.clone();
        p2.scene.entities[1].components.prop.as_mut().unwrap().tint = "#2266ff".into();
        p2.scene.entities[2].components.prop.as_mut().unwrap().tint = "#2266ff".into();
        let (ep1, baked) = run.swap_scene(&p2, "r1", "r2", PoseMode::Preserve).unwrap();
        assert_eq!(ep1.tick, 4);
        assert_eq!(ep1.kind.as_deref(), Some("scene"));
        assert!(!baked.is_empty(), "settled pose ops should report moved crate");
        assert!((run.state.play.as_ref().unwrap().poses["crate"].translation[0] - 1.0).abs() < 1e-4);
        assert_eq!(run.template().by_id("crate").unwrap().components.prop.as_ref().unwrap().tint, "#2266ff");

        // 2. SceneSwap with PoseMode::BakeSettled bakes the settled x=1.0 into the authored template.
        let (ep2, _) = run.swap_scene(&p2, "r2", "r3", PoseMode::BakeSettled).unwrap();
        assert_eq!(ep2.tick, 4);
        assert!((run.template().by_id("crate").unwrap().components.transform.translation[0] - 1.0).abs() < 1e-4);

        // 3. SceneSwap with PoseMode::Authored snaps crate back to authored x=0.0.
        let mut p3 = p2.clone();
        p3.scene.entities[1].components.transform.translation = [0.0, 2.0, 0.0];
        let (ep3, _) = run.swap_scene(&p3, "r3", "r4", PoseMode::Authored).unwrap();
        assert_eq!(ep3.tick, 4);
        assert!((run.state.play.as_ref().unwrap().poses["crate"].translation[0] - 0.0).abs() < 1e-4);

        // 4. ProgramSwap hot-reloads gameplay script at tick 4; tick 5 runs new logic.
        let s2 = "return { step(f) { return { state: { v: 99, t: f.tick }, actors: { crate: { translation: [5, 2, 0] } } } } }";
        let mut p4 = p3.clone();
        p4.scripts.insert(p4.game.rules.clone(), s2.into());
        let c2 = crate::cook_rules(s2).unwrap();
        let ep4 = run.reload_program(&p4, &c2, "r4", "r5").unwrap();
        assert_eq!(ep4.tick, 4);
        assert_eq!(ep4.kind.as_deref(), Some("program"));

        // Invalid bytecode fails without corrupting the run.
        let digest_before = run.state.digest();
        assert!(run.reload_program(&p4, b"not valid psbc", "r5", "r6").is_err());
        assert_eq!(run.state.digest(), digest_before);
        assert_eq!(run.revision_at("r0"), "r5");

        // Advancing from T=4 -> T=5 runs the newly reloaded script!
        run.advance(1).unwrap();
        assert_eq!(run.state.tick, 5);
        assert_eq!(run.state.play.as_ref().unwrap().state["v"], json!(99));
        assert!((run.state.play.as_ref().unwrap().poses["crate"].translation[0] - 5.0).abs() < 1e-4);
    }

    #[test]
    fn scene_swaps_carry_runtime_parameters() {
        let s = "return { step(f) { return { state: { glow: f.params.glow ?? null, size: f.params.size } } } }";
        let code = crate::cook_rules(s).unwrap();
        let project = |params: Value| {
            let mut p = test_project(s);
            p.game.play.as_mut().unwrap().params = serde_json::from_value(params).unwrap();
            p
        };
        let old = project(json!({"size":{"type":"number","default":1.0,"max":8.0}}));
        let new = project(json!({
            "glow":{"type":"number","default":1.0,"max":10.0},
            "size":{"type":"number","default":2.0,"max":8.0}
        }));
        let mut run = Run::new(&old, &code, old.game.seed, 0).unwrap();
        // Compiled scripts still tell which fields they name.
        assert!(run.mentions("glow") && !run.mentions("coat"));
        run.advance(4).unwrap();
        let value = |run: &Run, name: &str| run.describe_params(None)["params"][name]["value"].clone();
        let state = |run: &Run, name: &str| run.state.play.as_ref().unwrap().state[name].as_f64();

        // An added parameter can be set. One nobody has set takes the new default.
        run.swap_scene(&new, "r1", "r2", PoseMode::Preserve).unwrap();
        assert_eq!(value(&run, "size"), json!(2.0));
        run.set_param("glow", json!(2.5)).unwrap();
        assert_eq!(run.describe_params(None)["params"]["glow"]["pending"], json!(2.5));
        // Going back before the write lands drops it with its parameter.
        run.swap_scene(&old, "r2", "r1", PoseMode::Preserve).unwrap();
        run.advance(1).unwrap();
        assert_eq!(state(&run, "glow"), None);

        run.swap_scene(&new, "r1", "r2", PoseMode::Preserve).unwrap();
        run.set_param("glow", json!(2.5)).unwrap();
        run.set_param("size", json!(5.0)).unwrap();
        run.advance(1).unwrap();
        assert_eq!((state(&run, "glow"), state(&run, "size")), (Some(2.5), Some(5.0)));
        assert!(run.describe_params(None)["params"]["glow"].get("pending").is_none());

        // A set value stays while its new declaration allows it, else the default returns.
        run.swap_scene(&old, "r2", "r1", PoseMode::Preserve).unwrap();
        assert_eq!(value(&run, "size"), json!(5.0));
        run.set_param("size", json!(6.0)).unwrap();
        let tight = project(json!({"size":{"type":"number","default":1.0,"max":3.0}}));
        run.swap_scene(&tight, "r1", "r3", PoseMode::Preserve).unwrap();
        run.advance(2).unwrap();
        assert_eq!(state(&run, "size"), Some(1.0));

        // An edit that takes a value away keeps it for the edit back, whether
        // the parameter goes, its range shrinks or the write still waits.
        run.swap_scene(&new, "r3", "r2", PoseMode::Preserve).unwrap();
        run.advance(1).unwrap();
        assert_eq!((state(&run, "glow"), state(&run, "size")), (Some(2.5), Some(6.0)));
        run.set_param("glow", json!(7.5)).unwrap();
        run.swap_scene(&old, "r2", "r1", PoseMode::Preserve).unwrap();
        run.advance(3).unwrap();
        assert_eq!(state(&run, "glow"), None);
        run.swap_scene(&new, "r1", "r2", PoseMode::Preserve).unwrap();
        assert_eq!(run.describe_params(None)["params"]["glow"]["pending"], json!(7.5));
        run.advance(1).unwrap();
        assert_eq!(state(&run, "glow"), Some(7.5));
        // One set again in the narrower build is the newer of the two.
        run.set_param("size", json!(6.0)).unwrap();
        run.advance(1).unwrap();
        run.swap_scene(&tight, "r2", "r3", PoseMode::Preserve).unwrap();
        run.set_param("size", json!(2.0)).unwrap();
        run.advance(1).unwrap();
        run.swap_scene(&new, "r3", "r2", PoseMode::Preserve).unwrap();
        run.advance(1).unwrap();
        assert_eq!(state(&run, "size"), Some(2.0));

        // A trigger goes on counting when an edit that removed it is undone.
        // The scene edit between the two must not lose the count.
        let mut armed = new.clone();
        armed.game.play.as_mut().unwrap().triggers = serde_json::from_value(json!({"blast":{}, "spare":{}})).unwrap();
        run.swap_scene(&armed, "r2", "r4", PoseMode::Preserve).unwrap();
        for _ in 0..3 {
            run.trigger("blast", Value::Null).unwrap();
            run.advance(1).unwrap();
        }
        let blast = |run: &Run| run.describe_params(None)["triggers"]["blast"].clone();
        let fired = blast(&run);
        assert_eq!(fired["count"], json!(3));
        run.swap_scene(&new, "r4", "r2", PoseMode::Preserve).unwrap();
        run.advance(1).unwrap();
        assert!(blast(&run).is_null());
        run.swap_scene(&old, "r2", "r1", PoseMode::Preserve).unwrap();
        run.swap_scene(&armed, "r1", "r4", PoseMode::Preserve).unwrap();
        assert_eq!(blast(&run), fired);
        run.trigger("blast", Value::Null).unwrap();
        run.advance(1).unwrap();
        assert_eq!(blast(&run)["count"], json!(4));
        assert!(run.state.play.as_ref().unwrap().params.retired.is_empty());

        // The recording leads to the same state.
        let recording = run.recording();
        assert_eq!(run.recording_text(), serde_json::to_string(&recording).unwrap());
        let mut again = run.fork_empty().unwrap();
        again.restore(&recording).unwrap();
        assert_eq!(again.state.digest(), run.state.digest());
    }

    /// A crate that falls onto hills, a stack of a shelf with a lamp on it, and a post.
    fn falling()->Run{
        let s="return { step(f) { return { state: {} } } }";
        let mut p=test_project(s);
        p.game.terrain=Some(serde_json::from_value(json!({"form":"hills","relief":3.0,"wavelength":60.0})).unwrap());
        p.scene.entities.truncate(1);
        let mut put=|id:&str,parent:Option<&str>,c:Value|p.scene.entities.push(serde_json::from_value(json!({"id":id,"name":id,"parent":parent,"components":c})).unwrap());
        put("crate",None,json!({"Transform":{"translation":[20,3,8]},"Body":{"kind":"dynamic","mass":5,"shape":{"type":"box","halfExtents":[0.5,0.5,0.5]}}}));
        put("other",None,json!({"Transform":{"translation":[28,3,8]},"Body":{"kind":"dynamic","mass":5,"shape":{"type":"box","halfExtents":[0.5,0.5,0.5]}}}));
        put("shelf",None,json!({"Transform":{"translation":[10,1,5],"rotation":[0,0.6,0,0.8]},"Driver":{}}));
        put("lamp",Some("shelf"),json!({"Transform":{"translation":[0,0.5,1]},"Driver":{}}));
        let code=crate::cook_rules(s).unwrap();
        Run::new(&p,&code,p.game.seed,0).unwrap()
    }
    fn body(run:&Run,id:&str)->crate::physics::Pose{run.state.play.as_ref().unwrap().physics.pose(id).unwrap().clone()}
    fn near(a:[f32;3],b:[f32;3],by:f32)->bool{a.iter().zip(b).all(|(a,b)|(a-b).abs()<=by)}

    #[test]
    fn a_body_goes_where_the_project_puts_it_and_the_others_go_on(){
        let mut run=falling();
        run.advance(90).unwrap();
        let (crate_at,other)=(body(&run,"crate"),body(&run,"other"));
        let mut p=run.template().clone();
        p.scene.entities[1].components.transform.translation=[-6.,2.,4.];
        run.swap_scene(&p,"r1","r2",PoseMode::Preserve).unwrap();
        let ground=p.game.terrain().height(-6.,4.);
        let now=body(&run,"crate");
        assert!(near(now.translation,[-6.,2.+ground,4.],1e-5),"{:?} from {:?}",now.translation,crate_at.translation);
        assert_eq!(now.velocity,[0.;3]);
        assert_eq!(run.state.play.as_ref().unwrap().poses["crate"].translation,now.translation);
        let still=body(&run,"other");
        assert_eq!((still.translation,still.velocity),(other.translation,other.velocity));
        // It falls from there.
        run.advance(60).unwrap();
        assert!(body(&run,"crate").translation[1]<1.5+ground);
        // A change that leaves its place alone doesn't touch it.
        let before=body(&run,"crate");
        p.scene.entities[1].name="Box".into();
        run.swap_scene(&p,"r2","r3",PoseMode::Preserve).unwrap();
        assert_eq!(body(&run,"crate").translation,before.translation);
        // What hangs on a moved object moves with it.
        p.scene.entities[3].components.transform.translation=[0.,1.,0.];
        let lamp=run.state.play.as_ref().unwrap().poses["lamp"].translation;
        run.swap_scene(&p,"r3","r4",PoseMode::Preserve).unwrap();
        let fresh=Run::new(&p,&run.code,p.game.seed,0).unwrap();
        let poses=|r:&Run|r.state.play.as_ref().unwrap().poses["lamp"].translation;
        assert_ne!(poses(&run),lamp);assert_eq!(poses(&run),poses(&fresh));
    }

    #[test]
    fn settled_places_are_stored_as_the_project_counts_them(){
        let mut run=falling();
        assert_eq!(run.settled_pose_ops(),Vec::<Value>::new(),"nothing has moved yet");
        run.advance(400).unwrap();
        let ids=|ops:&[Value]|ops.iter().map(|o|o["entity"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        let ops=run.settled_pose_ops();
        assert_eq!(ids(&ops),["crate","other"]);
        // A game that starts with them has everything where it lay.
        let mut p=run.template().clone();
        for op in &ops{
            let e=p.scene.entities.iter_mut().find(|e|e.id==op["entity"].as_str().unwrap()).unwrap();
            e.components.transform=serde_json::from_value(op["value"].clone()).unwrap();
        }
        let fresh=Run::new(&p,&run.code,p.game.seed,0).unwrap();
        for id in ["crate","other"]{assert!(near(body(&fresh,id).translation,body(&run,id).translation,1e-3),"{id}");}
        assert_eq!(fresh.settled_pose_ops(),Vec::<Value>::new());
        // The swap after such a patch leaves the picture as it is.
        let before=body(&run,"crate").translation;
        run.swap_scene(&p,"r1","r2",PoseMode::BakeSettled).unwrap();
        assert!(near(body(&run,"crate").translation,before,1e-3));
        assert_eq!(run.settled_pose_ops(),Vec::<Value>::new(),"a second time has nothing to do");
        // An object that a game has carried off takes along what hangs on it, or that would come
        // to stand somewhere else.
        let play=run.state.play.as_mut().unwrap();
        play.poses.get_mut("shelf").unwrap().translation[0]+=2.;
        let ops=run.settled_pose_ops();
        assert_eq!(ids(&ops),["shelf","lamp"]);
        for op in &ops{
            let e=p.scene.entities.iter_mut().find(|e|e.id==op["entity"].as_str().unwrap()).unwrap();
            e.components.transform=serde_json::from_value(op["value"].clone()).unwrap();
        }
        let fresh=Run::new(&p,&run.code,p.game.seed,0).unwrap();
        for id in ["shelf","lamp"]{
            let at=|r:&Run|r.state.play.as_ref().unwrap().poses[id].translation;
            assert!(near(at(&fresh),at(&run),1e-3),"{id}");
        }
    }
}
