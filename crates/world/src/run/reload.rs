//! Trusted module epochs. A recording contains project revision IDs and digests,
//! never bytecode. Only the project host can resolve a historical revision.
use super::*;
use std::sync::Arc;
mod inputs;
pub use inputs::{InputChange, InputReceipt, InputReview, PendingInput};
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct Epoch{
    pub tick:u32,pub from:String,pub to:String,pub source:String,pub target:String,
    pub before:String,pub after:String,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub input:Option<InputReceipt>,
}
#[derive(Clone)]
pub(super) struct Edition{
    template:Arc<Project>,nav:Navigation,code:Arc<Vec<u8>>,simulation:String,
}
#[derive(Clone)]
pub(super) struct Transition{
    pub(super) epoch:Epoch,previous:Edition,next:Edition,
}
fn topology(p:&Project)->String{
    let actors:Vec<_>=p.scene.entities.iter().filter_map(|e|{
        let c=&e.components;
        if c.body.is_none()&&c.driver.is_none()&&c.collider.is_none(){return None}
        let bindings=c.driver.as_ref().map(|d|(&d.pool,d.bindings.iter().map(|(k,b)|(k,&b.module)).collect::<Vec<_>>()));
        Some((&e.id,&e.parent,&c.transform,&c.body,&c.collider,bindings))
    }).collect();
    let base=fingerprint(&(&p.game.id,&p.game.scene,&p.game.terrain,p.game.environment.water_y,p.game.play.as_ref().map(|c|(&c.physics,&c.levels,&c.plugins)),p.game.tick_limit,actors,crate::levels::layout_signature(p)));
    crate::plugins::simulation::bind(p,base)
}
impl Run{
    fn edition(&self)->Edition{Edition{template:self.template.clone(),nav:self.nav.clone(),code:Arc::new(self.code.clone()),simulation:self.simulation.clone()}}
    fn use_edition(&mut self,e:&Edition,rules:Rules){
        self.loading=None;self.template=e.template.clone();self.nav=e.nav.clone();self.code=(*e.code).clone();self.simulation=e.simulation.clone();self.rules=rules;
    }
    pub(super) fn rewind_rules(&mut self,tick:Option<u32>)->Result<()>{
        if self.transitions.is_empty(){self.rules=Rules::new(&self.code)?;return Ok(())}
        self.applied=self.transitions.partition_point(|e|tick.is_some_and(|t|e.epoch.tick<=t));
        let e=if self.applied==0{&self.transitions[0].previous}else{&self.transitions[self.applied-1].next};
        let e=e.clone();self.use_edition(&e,Rules::new(e.code.as_slice())?);Ok(())
    }
    fn try_edition(&self,e:&Edition)->Result<(State,Rules)>{
        if inputs::changed(&self.template,&e.template) {
            return Err("restart_required: a compiled plugin input changed. Review and name that input explicitly".into())
        }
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
        let reply=sdk::dispatch(game,frame,nav,state.tick,state.seed,&mut rules,&mut Scratch::default(),&mut Step::default(),true)?;
        game.state=reply["state"].clone();
        state.invariant()?;
        Ok((state,rules))
    }
/// Atomically replace a running module at the current committed tick.
    pub fn reload(&mut self,next:&Run,from:&str,to:&str)->Result<Epoch>{
        if !self.interventions().is_empty(){return Err("restore a clean snapshot before reloading code".into())}
        if self.transitions.len()>=32{return Err("at most 32 code epochs per run".into())}
        let next=next.edition();
        let (state,rules)=self.try_edition(&next)?;
        let epoch=Epoch{tick:self.state.tick,from:from.into(),to:to.into(),source:self.simulation.clone(),
            target:next.simulation.clone(),before:self.state.digest(),after:state.digest(),input:None};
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
        if self.state.tick!=0||self.transitions.len()>=32||*source!=epoch.source||next.simulation!=epoch.target||
           self.transitions.last().is_some_and(|t|t.epoch.tick>epoch.tick)||epoch.tick>self.initial.limit{
            return Err("wrong module for recording epoch".into())
        }
        let previous=self.transitions.last().map_or_else(||self.edition(),|t|t.next.clone());
        // Build-backed runs omit authoring metadata. Reconstruct an input
        // epoch on its original template and copy only the verified product.
        let next=if let Some(receipt)=&epoch.input {
            Self::trust_input(&previous,next,receipt)?
        }else{next.edition()};
        self.transitions.push(Transition{epoch,previous,next});
        Ok(())
    }
    fn accept(&mut self,t:&Transition,state:State,rules:Rules){
        self.use_edition(&t.next,rules);
        let kind=if t.epoch.input.is_some(){"plugin.inputChanged"}else{"module.reloaded"};
        self.events.push(Event::new(state.tick,kind,None,None,None,&json!(t.epoch).to_string()));
        self.state=state;self.applied+=1;self.paused_error=None;
    }
    pub(super) fn cross_epoch(&mut self)->Result<()>{
        while let Some(t)=self.transitions.get(self.applied).filter(|t|t.epoch.tick==self.state.tick).cloned(){
            if self.state.digest()!=t.epoch.before||self.simulation!=t.epoch.source{return Err("pre-migration state mismatch".into())}
            let (state,rules)=if let Some(receipt)=&t.epoch.input{
                self.replay_input(&t.next,receipt)?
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
