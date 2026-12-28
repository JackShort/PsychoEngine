use crate::*;
mod ahead;
mod reload;
mod numbers;
mod kept;
mod parked;
mod replay;
mod tape;
mod seen;
#[cfg(test)]mod sharing_tests;
pub use ahead::Ahead;
pub use kept::Kept;
pub use parked::Parked;
pub use replay::Replay;
pub use tape::Tape;
pub use numbers::portable_numbers;
mod hud;
#[path="run/levels.rs"]mod level_runtime;
mod experiment;
pub use experiment::{Locks,Intervention};
pub use reload::{Epoch,PoseMode};
use serde::{Serialize,Deserialize};
use std::collections::{BTreeMap,VecDeque};
use serde_json::{json,Value};
pub const SNAP_INTERVAL:u32=120;
const SNAP_CAP:u32=24;
/// How many of the last snapshots stay close together, so that a step back computes little.
const SNAP_NEAR:u32=4;
/// The ticks between two of the older snapshots of a run that is at `tick`. They lie farther apart
/// the longer it has played, so that a few of them span all of it. Each one holds what the next
/// ticks change.
fn snap_interval(tick:u32)->u32{
    SNAP_INTERVAL.saturating_mul(tick.div_ceil(SNAP_INTERVAL*SNAP_CAP).next_power_of_two())
}
/// How the error of `Run::restore_across` begins for a save that this version can't go on from.
pub const OTHER_VERSION:&str="other_version";

#[derive(Clone,Serialize,Deserialize,PartialEq,Debug)]
#[serde(deny_unknown_fields)]
pub struct Recording{
    #[serde(default,skip_serializing_if="Vec::is_empty")]pub epochs:Vec<Epoch>,
    pub version:u32,pub simulation:String,pub seed:u32,pub seat:u8,
    pub inputs:Vec<Command>,pub ticks:u32,pub digest:String,
    /// `State::seen` at the last tick. Recordings from before it lack it.
    #[serde(default,skip_serializing_if="String::is_empty")]pub seen:String,
    pub integrity:String,
}
impl Recording{
    fn seal(&mut self){self.integrity.clear();self.integrity=fingerprint(self);}
    /// One recording of [stretches](Run::stretch) up to the first that does not go on from the last.
    pub fn joined(stretches:impl IntoIterator<Item=Self>)->Option<Self>{
        let mut stretches=stretches.into_iter();
        let mut all=stretches.next()?;
        for next in stretches{
            let same=(all.version,all.seed,all.seat)==(next.version,next.seed,next.seat)&&all.simulation==next.simulation&&all.epochs==next.epochs;
            if !same||next.ticks<=all.ticks||next.inputs.iter().any(|c|c.tick<=all.ticks){break}
            all.ticks=next.ticks;all.inputs.extend(next.inputs);
        }
        all.digest.clear();all.seal();
        Some(all)
    }
}
#[derive(Clone)]
struct Snapshot {state:State,event_count:usize,receipt_count:usize}
/// Checkpoints accelerate interactive seeking. Durable recordings carry only trusted inputs and
/// a version-bound checksum. Loading never installs arbitrary caller-provided engine state.
/// `R` is `Rules`, or `Resting` on the way to another thread.
pub struct Run<R=Rules>{
 loading:Option<crate::levels::loader::Loader>,
 edits:Vec<Intervention>,
 transitions:Vec<reload::Transition>,applied:usize,
 /// Parameter values that a live edit took away, for the edit that undoes it.
 parted:BTreeMap<String,reload::Parted>,
 native_plugins:std::sync::Arc<crate::plugin::PluginRegistry>,
 pub state:State,pub nav:Navigation,pub simulation:String,
 /// The place where the run began, so that it can start there again at once. See `go`.
 opening:Option<std::sync::Arc<crate::levels::Opening>>,
 template:std::sync::Arc<Project>,pub initial:State,pub inputs:Tape,
 pub events:Vec<Event>,pub receipts:Vec<Receipt>,pub rules:R,
 code:Vec<u8>,keys:BTreeMap<String,u32>,cache:VecDeque<Snapshot>,temp:Scratch,
 pub horizon:u32,pub paused_error:Option<String>,
 pub(crate) exchange:crate::progress::Exchange,
 /// The seats of a split screen that somebody plays at, as the player last said.
 pub(crate) taken:Option<Vec<u8>>,
}
impl Run{
 /// Get the VMs of the game ready, so that the first tick need not start them.
 pub fn warm(&mut self)->Result<()>{
     self.rules.preflight()?;
     let calls=self.state.play.as_ref().and_then(|g|g.sdk.as_ref()).zip(self.nav.stage.as_ref().and_then(|s|s.plan.as_ref()))
         .map_or(0,|(store,plan)|crate::sdk::calls(store,&plan.config));
     self.rules.warm(calls)
 }
 pub fn new(project:&Project,code:&[u8],seed:u32,seat:u8)->Result<Self>{
     Self::new_with_navigation(project,code,seed,seat,&[])
 }
 /// Construct a `Run` with an explicit compiled `PluginRegistry` (e.g. isolated test registries).
 pub fn new_with_plugins(
     project:&Project,
     code:&[u8],
     seed:u32,
     seat:u8,
     registry:std::sync::Arc<crate::plugin::PluginRegistry>,
 )->Result<Self>{
     Self::new_with_navigation_and_plugins(project,code,seed,seat,&[],registry)
 }
 /// Optional immutable tile cache. The simulation also works without it.
 pub fn new_with_navigation(project:&Project,code:&[u8],seed:u32,seat:u8,tiles:&[u8])->Result<Self>{
     Self::new_with_navigation_and_plugins(
         project,
         code,
         seed,
         seat,
         tiles,
         std::sync::Arc::new(crate::plugin::global_sim_registry()),
     )
 }
 fn new_with_navigation_and_plugins(
     project:&Project,
     code:&[u8],
     seed:u32,
     seat:u8,
     tiles:&[u8],
     native_plugins:std::sync::Arc<crate::plugin::PluginRegistry>,
 )->Result<Self>{
     project.validate_with_plugins(&native_plugins)?;
     Self::of(project,code,seed,seat,tiles,native_plugins)
 }
 /// Whether the scripts hold a word, such as the name of a field that only a
 /// script can set. Compiled scripts keep the names they use.
 pub fn mentions(&self,word:&str)->bool{self.code.windows(word.len()).any(|at|at==word.as_bytes())}
 /// The `simulation` of the runs that this project and its compiled scripts give.
 pub fn identity(project:&Project,code:&[u8])->String{Self::named(project.simulation_id(),code)}
 fn named(simulation:String,code:&[u8])->String{fingerprint(&(simulation,digest(code),"world-6"))}
 /// A run of a project that was just validated with the registered plugins.
 pub fn of_valid(project:Valid,code:&[u8],seed:u32,seat:u8)->Result<Self>{
     Self::of(project.0,code,seed,seat,&[],std::sync::Arc::new(crate::plugin::global_sim_registry()))
 }
 fn of(
     project:&Project,
     code:&[u8],
     seed:u32,
     seat:u8,
     tiles:&[u8],
     native_plugins:std::sync::Arc<crate::plugin::PluginRegistry>,
 )->Result<Self>{
     native_plugins.validate_enabled(project.game.plugin_configs.keys())?;
     let template=std::sync::Arc::new(project.clone());
     let simulation=project.simulation_id();
     let source=if !tiles.is_empty() && crate::levels::stream::enabled(project){
         let mut w=crate::levels::stream::World::new(template.clone())?;
         w.install_navigation(&simulation,tiles);
         Some(std::sync::Arc::new(w))
     }else{None};
     let opening=crate::levels::Opening::new(&template,source,native_plugins.clone())?;
     let (state,nav)=(opening.state(seed,seat)?,opening.nav.clone());
     let id=Self::named(simulation,code);
     let rules=Rules::new(code)?;
     let mut this=Self{loading:None,edits:vec![],transitions:vec![],applied:0,parted:BTreeMap::new(),native_plugins,template,state:state.clone(),nav,opening:Some(std::sync::Arc::new(opening)),simulation:id,initial:state,inputs:Tape::default(),events:vec![],receipts:vec![],rules,code:code.to_vec(),keys:BTreeMap::new(),cache:VecDeque::new(),temp:Scratch::default(),horizon:0,paused_error:None,exchange:Default::default(),taken:None};
     this.opening();Ok(this)
 }
 fn opening(&mut self){
    self.events.push(Event::new(0,"match.started",&self.initial.seed.to_string()))
 }
 pub fn reset(&mut self,seed:u32,seat:u8)->Result<()>{
    if seat!=PLAYER_NONE&&seat!=0{return Err("invalid seat".into())}
    self.rewind_rules(None)?;
    self.loading=None;
    if crate::levels::config(&self.template).is_some(){
        let opening=match self.opening.take().filter(|o|std::sync::Arc::ptr_eq(&o.project,&self.template)){
            Some(opening)=>opening,
            None=>std::sync::Arc::new(crate::levels::Opening::new(&self.template,self.stream_world(),self.native_plugins.clone())?),
        };
        (self.initial,self.nav)=(opening.state(seed,seat)?,opening.nav.clone());
        self.opening=Some(opening);
    }else{self.initial=State::start(&self.template,&self.nav,seed,seat)?;}
    self.state=self.initial.clone();
    self.exchange=Default::default();
    self.horizon=0;self.inputs.clear();self.keys.clear();self.cache.clear();self.events.clear();self.receipts.clear();self.opening();
    self.paused_error=None;self.cross_epoch()?;self.cross_edits()
 }
 pub fn control(&mut self,input:Value)->Result<u32>{self.control_after(self.state.tick,input)}
 /// The same for the tick after `begun`, which `begin_ahead` or `extend_ahead` began last.
 pub fn control_after(&mut self,begun:u32,mut input:Value)->Result<u32>{
    let parsed=crate::network_view::parse_controls(&input)?;
    let held=parsed.flat;
    // Who plays is only recorded where a vote needs it, see `step`.
    if parsed.voters.is_some(){
        self.taken=parsed.voters;
        if let Some(fields)=input.as_object_mut(){fields.remove(crate::network_view::VOTERS);}
    }
    if self.state.play.is_none(){return Err("control requires a scripted scene".into())}
    let tick=self.state.tick;
    if self.state.result.is_some(){return Err("match_finished".into())}
    if tick<self.horizon{self.forget_future();}
    let current=self.state.play.as_ref().ok_or("control requires a scripted scene")?;
    // What the ticks on their way hold is not known yet.
    if begun==tick&&current.controls==held&&!crate::arcade::xr::input_changes(&current.xr,input.get("xr"))&&input.get("uiEvents").is_none()&&input.get("params").is_none()&&input.get("triggers").is_none(){return Ok(tick)}
    let next=begun+1;
    let seq=self.inputs.get(&next).map_or(0,Vec::len);
    let id=if seq==0{format!("axes-{next}")}else{format!("axes-{next}-{seq}")};
    self.issue(Command{action:Action::Input,seat:0,tick:next,id,input,..Default::default()})
 }
 pub fn set_param(&mut self,name:&str,value:Value)->Result<u32>{
    let stage=self.nav.stage.as_deref().ok_or("set_param requires a scripted scene")?;
    let spec=stage.param_specs.get(name).ok_or_else(||format!("unknown runtime parameter {name:?}"))?;
    if !spec.allows(crate::params::ParamSource::Host){return Err(format!("host writer not allowed for parameter {name:?}"))}
    let parsed=spec.parse_value(name,&value)?;
    if self.state.result.is_some(){return Err("match_finished".into())}
    let tick=self.state.tick;
    if tick<self.horizon{self.forget_future();}
    let next=tick+1;
    let seq=self.inputs.get(&next).map_or(0,Vec::len);
    self.issue(Command{
        action:Action::Input,seat:0,id:format!("param-{next}-{seq}"),
        input:serde_json::json!({"params":{name:parsed.to_json()}}),..Default::default()
    })
 }
 pub fn trigger(&mut self,name:&str,detail:Value)->Result<u32>{
    let stage=self.nav.stage.as_deref().ok_or("trigger requires a scripted scene")?;
    let spec=stage.trigger_specs.get(name).ok_or_else(||format!("unknown runtime trigger {name:?}"))?;
    if !spec.allows(crate::params::ParamSource::Host){return Err(format!("host writer not allowed for trigger {name:?}"))}
    if detail.to_string().len()>1024{return Err(format!("trigger {name:?} detail exceeds 1024 bytes"))}
    if self.state.result.is_some(){return Err("match_finished".into())}
    let tick=self.state.tick;
    if tick<self.horizon{self.forget_future();}
    let next=tick+1;
    let seq=self.inputs.get(&next).map_or(0,Vec::len);
    self.issue(Command{
        action:Action::Input,seat:0,id:format!("trigger-{next}-{seq}"),
        input:serde_json::json!({"triggers":[{"name":name,"detail":detail}]}),..Default::default()
    })
 }
 pub fn describe_params(&self,preview:Option<&BTreeMap<String,crate::params::ParamValue>>)->Value{
    let Some(stage)=self.nav.stage.as_deref() else{return serde_json::json!({"params":{},"triggers":{},"gpuBinding":"@params","gpuParamSlots":crate::params::GPU_PARAM_SLOTS,"gpuTriggerOffset":crate::params::GPU_PARAM_SLOTS})};
    let empty=crate::params::RuntimeParams::default();
    let active=self.state.play.as_ref().map_or(&empty,|p|&p.params);
    let mut out=active.describe(&stage.param_specs,&stage.trigger_specs,preview);
    // A write is committed by the next tick. Until then `value` is the old one.
    for command in self.inputs.get(&(self.state.tick+1)).into_iter().flatten(){
        for (name,value) in command.input.get("params").and_then(Value::as_object).into_iter().flatten(){
            if let Some(row)=out["params"].get_mut(name){row["pending"]=value.clone();}
        }
    }
    out
 }
 pub fn params_snapshot(&self,preview:Option<&BTreeMap<String,crate::params::ParamValue>>)->Value{
    let empty=crate::params::RuntimeParams::default();
    self.state.play.as_ref().map_or(&empty,|p|&p.params).snapshot(preview)
 }
 pub fn gpu_params(&self,preview:Option<&BTreeMap<String,crate::params::ParamValue>>)->[[f32;4];crate::params::GPU_PARAM_SLOTS*2]{
    let empty=crate::params::RuntimeParams::default();
    self.state.play.as_ref().map_or(&empty,|p|&p.params).pack_gpu(self.state.tick,preview)
 }
 /// Direct typed read access to an active compiled plugin's simulation state.
 pub fn plugin_state(&self, id: &str) -> Option<&dyn crate::plugin::PluginState> {
    self.state.play.as_ref()?.native_states.get_raw(id)
 }
 /// Collect point lights emitted by all active compiled `SimPlugin`s in topological order.
 pub fn collect_plugin_lights(&self, out: &mut Vec<crate::plugin::services::PluginLight>) {
    let (Some(stage), Some(host)) = (self.nav.stage.as_deref(), self.state.play.as_ref()) else {
        return;
    };
    for plugin in stage.native_plugins.iter() {
        if let Some(state) = host.native_states.get_raw(plugin.id())
            && let Some(feed) = plugin.light_feed(state)
        {
            feed.collect_lights(out);
        }
    }
 }
 /// Direct read access to the active compiled `WaterField` provider, if any.
 pub fn native_water_field(&self) -> Option<&dyn crate::plugin::services::WaterField> {
    let stage = self.nav.stage.as_deref()?;
    self.state.play.as_ref()?.native_water_field(stage)
 }
 // One changing control sample per tick plus the historical burst allowance.
 // Use the initial contract for both live input and recording restoration.
 fn input_capacity(&self)->usize{
    self.initial.limit.max(MAX_TICKS) as usize+1024
 }
 /// Record a new command. Both players and the tools write its numbers one way.
 pub fn issue(&mut self,mut input:Command)->Result<u32>{
    portable_numbers(&mut input.input);self.enqueue(input)
 }
 /// Queue a command exactly as it is written. Replays use this, because `integrity`
 /// covers the spelling of every number. New input goes through `issue`.
 pub fn enqueue(&mut self,mut input:Command)->Result<u32>{
    if self.state.play.is_none(){return Err("input_requires_play".into())}
    crate::arcade::controls(&input.input)?;
    if !valid_id(&input.id){return Err("invalid_input_id".into())}
    if let Some(&tick)=self.keys.get(&input.id){
        if input.tick==0{input.tick=tick}
        return if self.inputs[&tick].iter().any(|c|numbers::same(c,&input)){Ok(tick)}else{Err("request_key_mismatch".into())}
    }
    if self.state.result.is_some(){return Err("match_finished".into())}
    if input.tick==0{input.tick=self.state.tick+1}
    if input.tick<=self.state.tick||input.tick>self.state.limit{return Err("invalid_input_tick".into())}
    // A new branch replaces every future order, including those on this
    // tick. Check capacity before cutting so a rejected input is harmless.
    let branching=self.state.tick<self.horizon;
    let capacity=self.input_capacity();
    if self.keys.len()>=capacity && (!branching || self.keys.values().filter(|&&t|t<=self.state.tick).count()>=capacity){
        return Err("input_capacity".into())
    }
    let tick=input.tick;
    if !branching && self.inputs.get(&tick).is_some_and(|rows|rows.len()>=128){
        return Err("too_many_orders".into())
    }
    if branching{self.forget_future();}
    self.keys.insert(input.id.clone(),tick);
    self.inputs.push(input);Ok(tick)
 }
 /// Playing on from an earlier tick drops what was recorded after it.
 fn forget_future(&mut self){
    let tick=self.state.tick;
    self.inputs.cut(tick);self.keys.retain(|_,t|*t<=tick);
    self.horizon=tick;self.transitions.truncate(self.applied);self.edits.retain(|e|e.tick<=tick);
 }
 /// Optional observer for pass timing. No reading enters the authoritative state, script or replay.
 pub fn observe(&mut self,clock:Option<fn()->f64>){self.temp.clock=clock}
 pub fn capture_profiles(&mut self,clock:fn()->f64){
    self.observe(Some(clock));self.temp.profile.capture=true;self.instrument(true);
 }
 /// Drop all profiling samples and clocks between independent measurements.
 pub fn clear_profiles(&mut self){self.observe(None);self.temp.profile=Default::default();}
 pub fn instrument(&mut self,enabled:bool){self.temp.profile.metrics.enabled=enabled;}
 pub fn drain_metrics(&mut self)->Value{self.temp.profile.metrics.drain()}
 pub fn profiles(&self)->&crate::sdk::Profiler{&self.temp.profile}
 pub fn timing_boundaries(&self)->[f64;7]{self.temp.elapsed}
 pub fn timing(&self)->[f32;7]{
     let [a,b,c,d,e,f,g]=self.temp.elapsed;
     [self.state.tick as f32,(g-a)as f32,(c-b)as f32,(d-a)as f32,(e-d)as f32,(f-e)as f32,(g-f)as f32]
 }
 /// The control that seats vote with in the next tick to skip a sequence, if they do.
 pub fn voting(&self)->Option<&str>{self.state.play.as_ref()?.vote(self.state.tick+1).map(|(key,_)|key)}
 /// What tells the next tick that these seats, in rising order, may vote. `None` if nobody votes
 /// or it knows, so that a recording only has the changes.
 pub fn name_voters(&self,seats:&[u8])->Option<Command>{
    let (_,known)=self.state.play.as_ref()?.vote(self.state.tick+1)?;
    if known==Some(seats){return None}
    let tick=self.state.tick+1;
    Some(Command{action:Action::Input,seat:0,tick,id:format!("voters-{tick}"),input:serde_json::json!({crate::network_view::VOTERS:seats})})
 }
 pub fn step(&mut self)->Result<()>{
    if let Some(e)=&self.paused_error{return Err(e.clone())}
    self.hand_progress();
    if self.state.tick>=self.horizon && let Some(command)=self.taken.as_ref().and_then(|seats|self.name_voters(seats)){let _=self.enqueue(command);}
    let next=self.state.tick+1;
    let observation=self.temp.clock.filter(|_|self.temp.profile.capture).map(|now|{
        (now(),self.active_level().and_then(|v|v.pending.as_ref()).is_some_and(|p|p.at==next))
    });
    let result=self.step_level(next).and_then(|step|{
        if next%SNAP_INTERVAL==0{self.state.invariant()?;}
        Ok(step)
    });
    let step=self.stepped(next,result)?;
    self.publish(next,step)?;
    self.temp.measure(6);
    if let Some((start,loading))=observation{
        self.temp.profile.finish_tick(&self.state,start,loading,self.temp.elapsed);
    }
    Ok(())
 }
 /// A tick that failed stops the run where it is.
 fn stepped<T>(&mut self,next:u32,result:Result<T>)->Result<T>{
    result.map_err(|e|{
        self.rules.invalidate();
        let inputs=self.inputs.get(&next).map_or_else(String::new,|rows|{
            let ids=rows.iter().take(8).map(|v|v.id.as_str()).collect::<Vec<_>>().join(",");
            format!(" [input {ids}, {} total]",rows.len())
        });
        let message=format!("gameplay tick {next} stopped before commit: {e}{inputs}");
        self.paused_error=Some(message.clone());message
    })
 }
 /// Everything of a tick but its state, which is in place.
 fn publish(&mut self,next:u32,step:Step)->Result<()>{
    self.events.extend(step.events);self.receipts.extend(step.receipts);
    self.keep_progress(next,next>self.horizon,step.progress);
    self.horizon=self.horizon.max(next);self.write_inputs();
    self.cross_epoch()?;self.cross_edits()?;
    self.prefetch_level();
    // Opt out of retaining extra copies of a large changing world. Keep the input tape and
    // any state a save opened on, so seeks can still replay from that state or the opening.
    if next%SNAP_INTERVAL==0 && self.template.game.cache_seeks.unwrap_or(true){
       let (every,near)=(snap_interval(next),next.saturating_sub(SNAP_NEAR*SNAP_INTERVAL));
       // The first one can be where a saved game went on.
       let first=self.cache.front().map(|s|s.state.tick);
       let (kept,gone)=self.cache.drain(..).partition(|s|{let at=s.state.tick;Some(at)==first||at%every==0||at>near});
       self.cache=kept;crate::parallel::discard::<VecDeque<_>>(gone);
       self.cache.push_back(Snapshot{state:self.state.clone(),event_count:self.events.len(),receipt_count:self.receipts.len()});
    }
    Ok(())
 }
 pub fn advance(&mut self,n:u32)->Result<u32>{
    let end=self.state.tick.saturating_add(n).min(self.state.limit);
    while self.state.tick<end&&self.state.result.is_none(){self.step()?}
    Ok(self.state.tick)
 }
 pub fn seek(&mut self,tick:u32)->Result<u32>{
    if tick>self.horizon{return Err("seek_past_recording".into())}
    if self.state.tick>tick||self.paused_error.is_some(){
        while self.cache.back().is_some_and(|s|s.state.tick>tick){self.cache.pop_back();}
        if let Some(snap)=self.cache.back(){
            self.state=snap.state.clone();self.events.truncate(snap.event_count);self.receipts.truncate(snap.receipt_count);
        }else{self.state=self.initial.clone();self.events.clear();self.opening();self.receipts.clear();}
        self.rewind_rules(self.cache.back().map(|s|s.state.tick))?;
        self.loading=None;self.sync_level()?;
        self.cross_epoch()?;
        if self.cache.is_empty(){self.cross_edits()?;}
        self.paused_error=None;
    }
    self.advance(tick-self.state.tick)
 }
 pub fn recording(&self)->Recording{
   let mut r=Recording{inputs:self.inputs.values().flatten().cloned().collect(),..self.frame(self.state.digest(),self.state.seen())};
   r.seal();r
 }
 /// The recording of the ticks after `after` alone, for a journal that is written while the game
 /// plays. It has no digest, because that takes the whole state.
 pub fn stretch(&self,after:u32)->Recording{
   let played=self.inputs.range(after.saturating_add(1)..).take_while(|(t,_)|**t<=self.state.tick);
   Recording{inputs:played.flat_map(|(_,v)|v).cloned().collect(),..self.frame(String::new(),String::new())}
 }
 /// Whether this run gives just this recording. An older one lacks `seen`, and what a journal
 /// kept has no digest either.
 fn recorded(&self,r:&Recording)->bool{
   let mut now=self.recording();
   if r.digest.is_empty(){now.digest.clear();}
   if r.seen.is_empty(){now.seen.clear();now.seal();}
   now==*r
 }
 pub fn restore(&mut self,r:&Recording)->Result<()>{self.restore_observed(r,&mut |_|Ok(()))}
 /// Restore while a read-only observer sees every committed tick from 0 to the recorded
 /// tick, in order. It runs before the recording is verified. Trust it only on Ok.
 pub fn restore_observed(&mut self,r:&Recording,see:&mut dyn FnMut(&Run)->Result<()>)->Result<()>{
    let r=&*r.as_written();
    let mut fresh=self.loaded(r)?;
    see(&fresh)?;
    let end=r.ticks.min(fresh.state.limit);
    while fresh.state.tick<end&&fresh.state.result.is_none(){fresh.step()?;see(&fresh)?;}
    fresh.state.invariant()?;
    if !fresh.recorded(r){return Err("recording_mismatch".into())}
    fresh.exchange=Default::default();*self=fresh; Ok(())
 }
 /// Restore what any version of this game recorded, if its inputs lead to the same state here.
 /// The digest covers the whole state, so an equal one proves that the run can go on. Another
 /// engine may keep other things in its state, so an equal `State::seen` is enough as well:
 /// the player finds all as it was, and the run goes on from what this engine replayed. The
 /// identity can't: it changes with every script, and an engine may move bodies in another
 /// way under the same one. A save that does not fit gives `OTHER_VERSION`. What a journal kept
 /// has no digest, so only the version that wrote it takes it.
 /// `Run::replay` does it in parts.
 pub fn restore_across(&mut self,r:&Recording)->Result<()>{
    let mut replay=self.replay(r,&[],"")?;
    while !replay.advance(||false)?{}
    *self=replay.finish()?;Ok(())
 }
 /// Restore without a replay, from what an earlier run had at the last tick of `r`: what it
 /// `saved`, its events and its receipts. Debug drawing is not there until the next tick.
 pub fn restore_from(&mut self,r:&Recording,saved:&[u8],events:Vec<Event>,receipts:Vec<Receipt>)->Result<()>{
    *self=self.resumed(r,saved,events,receipts)?;Ok(())
 }
 fn resumed(&self,r:&Recording,saved:&[u8],events:Vec<Event>,receipts:Vec<Receipt>)->Result<Self>{
    let r=&*r.as_written();
    let mut fresh=self.loaded(r)?;
    fresh.resume(saved)?;
    if !fresh.recorded(r){return Err("recording_mismatch".into())}
    fresh.take_over(events,receipts);
    Ok(fresh)
 }
 /// The events and receipts of a run that was just resumed.
 fn take_over(&mut self,events:Vec<Event>,receipts:Vec<Receipt>){
    self.events=events;self.receipts=receipts;
    if let Some(snap)=self.cache.back_mut(){(snap.event_count,snap.receipt_count)=(self.events.len(),self.receipts.len());}
 }
 /// A run at tick 0 with all inputs of `r`.
 fn loaded(&self,r:&Recording)->Result<Self>{
    if r.inputs.len()>self.input_capacity()||r.version!=ENGINE_API||r.epochs!=self.epochs()||(r.epochs.is_empty()&&r.simulation!=self.simulation)||r.ticks>self.state.limit{return Err("incompatible_recording".into())}
    let mut fresh=self.fork_empty()?;
    fresh.instrument(self.temp.profile.metrics.enabled);
    if self.temp.profile.capture{
        fresh.temp.profile.capture=true;fresh.temp.clock=self.temp.clock;
    }
    fresh.reset(r.seed,r.seat)?;
    for cmd in &r.inputs{fresh.enqueue(cmd.clone())?;}
    Ok(fresh)
 }
 /// What `resume` needs to go on from here: the JSON that the digest covers, and after a line
 /// break the births of particles, which it leaves out.
 pub fn saved(&self)->Result<Vec<u8>>{
    let mut out=self.state.text().map_err(|e|e.to_string())?;
    out.push(b'\n');
    if let Some(play)=&self.state.play{serde_json::to_writer(&mut out,&play.emission).map_err(|e|e.to_string())?;}
    Ok(out)
 }
 /// Go on from what an earlier run had `saved`. That run must have had the same build, project,
 /// code, seed and seat, and the same inputs up to its tick. Its events and debug drawing don't
 /// come back. After an error only `reset` makes this run usable again.
 pub fn resume(&mut self,saved:&[u8])->Result<()>{
    if !self.transitions.is_empty()||!self.edits.is_empty(){return Err("a run with live edits cannot resume".into())}
    // JSON written without spacing has no line breaks.
    let cut=saved.iter().position(|b|*b==b'\n').ok_or("the state is cut off")?;
    let (state,emission)=(&saved[..cut],&saved[cut+1..]);
    let mut next:State=serde_json::from_slice(state).map_err(|e|e.to_string())?;
    // Plugin states decode to plain bytes. Live ones take them in.
    if let (Some(play),Some(opening))=(&mut next.play,&self.initial.play){
        let mut live=opening.native_states.clone();
        live.restore_from_snapshots(&play.native_states.snapshot_map())?;
        play.native_states=live;
    }
    if let Some(play)=&mut next.play{
        play.emission=serde_json::from_slice(emission).map_err(|e|e.to_string())?;
        // The digest leaves the births out, and nothing after this doubts them.
        let written=serde_json::to_vec(&play.emission).map_err(|e|e.to_string())?==emission;
        if !written||!play.emission.fits(next.tick)||!play.emitter_trails.values().all(|t|t.fits(next.tick)){return Err("the births of particles do not fit the state".into())}
    }
    next.invariant()?;
    if serde_json::to_vec(&next).map_err(|e|e.to_string())?!=state{return Err("the state does not survive a round trip".into())}
    self.rewind_rules(None)?;
    self.horizon=self.horizon.max(next.tick);self.state=next;
    self.loading=None;self.cache.clear();self.events.clear();self.receipts.clear();self.paused_error=None;
    self.sync_level()?;self.state.refresh_plugins(&self.nav)?;
    if let (Some(store),Some(stage))=(self.state.play.as_ref().and_then(|p|p.sdk.as_ref()),self.nav.stage.as_deref())
        &&!store.fits(stage){return Err("the scripts of the state are not those of the scene".into())}
    // So going back to a tick soon after this one does not need the state again.
    self.cache.push_back(Snapshot{state:self.state.clone(),event_count:0,receipt_count:0});
    self.write_inputs();Ok(())
 }
 /// The tick that `seek` would replay from to reach `tick`.
 pub fn nearest(&self,tick:u32)->u32{
    if self.state.tick<=tick&&self.paused_error.is_none(){return self.state.tick}
    self.cache.iter().rev().map(|s|s.state.tick).find(|at|*at<=tick).unwrap_or(0)
 }
 fn fork_empty(&self)->Result<Self>{self.blank()?.wake()}
 /// Another run of the same game at its opening state. It has no VM yet, so it can go to another thread.
 pub fn blank(&self)->Result<Run<Resting>>{
    Ok(Run{loading:None,opening:self.opening.clone(),edits:self.edits.clone(),transitions:self.transitions.clone(),applied:0,parted:BTreeMap::new(),native_plugins:self.native_plugins.clone(),template:self.template.clone(),state:self.initial.clone(),nav:self.nav.clone(),simulation:self.simulation.clone(),initial:self.initial.clone(),code:self.code.clone(),
        rules:Resting::new(&self.code)?,inputs:Tape::default(),events:vec![],receipts:vec![],keys:BTreeMap::new(),cache:VecDeque::new(),temp:Scratch::default(),horizon:0,paused_error:None,exchange:Default::default(),taken:None})
 }
 pub fn branch(&self,tick:u32)->Result<Self>{
    if tick>self.horizon{return Err("seek_past_recording".into())}
    let mut fresh=self.fork_empty()?;
    fresh.edits.retain(|e|e.tick<=tick);
    fresh.transitions.retain(|t|t.epoch.tick<=tick);
    if fresh.transitions.is_empty()&&!self.transitions.is_empty(){
        fresh.transitions=self.transitions.clone();fresh.rewind_rules(None)?;fresh.transitions.clear();
    }
    fresh.reset(self.initial.seed,self.initial.player)?;
    for cmd in self.inputs.range(..=tick).flat_map(|(_,v)|v){fresh.enqueue(cmd.clone())?;}
    fresh.advance(tick)?;
    Ok(fresh)
 }
 pub fn template(&self)->&Project{&self.template}
 pub fn budget_telemetry(&self)->Value{
   let budgets=self.template.budgets();
   let mut report=match &self.state.play{
     Some(game)=>game.telemetry.report(budgets),
     None=>crate::BudgetTelemetry::default().report(budgets),
   };
   report["scriptHeapBytes"]=json!(self.rules.heap_bytes());
   report
 }
 pub fn inspect(&self)->Value{
   let mut summary=self.state.summary();
   if let Some(level)=self.level_view(){summary["play"]["level"]=level}
   summary["digest"]=json!(self.state.digest());
   summary["simulation"]=json!(self.simulation);summary["horizon"]=json!(self.horizon);
   if !self.transitions.is_empty(){summary["epochs"]=json!(self.epochs());summary["epoch"]=json!(self.applied);}
   summary["script"]=json!({"calls":self.rules.invocations,"requests":self.rules.evaluated,"heap":self.rules.heap_bytes()});
   summary["events"]=json!(self.events.len());summary["error"]=json!(self.paused_error);
   summary
 }
}

pub fn first_diff(a:&serde_json::Value,b:&serde_json::Value,path:&str)->Option<Value>{
 if a==b{return None}
 match (a,b){
 (Value::Object(l),Value::Object(r))=>{
  for key in l.keys().chain(r.keys()){
    let p=format!("{path}/{key}");
    if l.contains_key(key)!=r.contains_key(key){return Some(json!({"path":p,"left":l.get(key),"right":r.get(key)}))}
    if let Some(change)=first_diff(&l[key],&r[key],&p){return Some(change)}
  }
 },
 (Value::Array(l),Value::Array(r)) if l.len()==r.len()=>{
    for (n,(a,b)) in l.iter().zip(r).enumerate(){if let Some(change)=first_diff(a,b,&format!("{path}/{n}")){return Some(change)}}
 },
 _=>return Some(json!({"path":path,"left":a,"right":b}))
 }
 None
}
