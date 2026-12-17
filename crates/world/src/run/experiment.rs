//! A separate development ledger. Intervention rows can only be installed by
//! the native host. They are never decoded from player recordings.
use super::*;
use std::collections::BTreeSet;

#[derive(Debug,Default,Clone,Serialize,Deserialize,PartialEq)]
#[serde(default,rename_all="camelCase",deny_unknown_fields)]
pub struct Locks{
    pub actors:BTreeSet<String>,
    pub systems:BTreeSet<String>,
}
impl Locks{
    pub fn has(&self,system:&str)->bool{self.systems.contains(system)}
    fn validate(&self,game:&Arcade)->Result<()>{
        if self.systems.iter().any(|s|!matches!(&s[..],"physics"|"animation"|"camera"|"scripts"|"audio"|"weather")){
            return Err("freeze systems can include physics, animation, camera, scripts, weather or audio".into())
        }
        for id in &self.actors{active(game,id)?;}
        Ok(())
    }
}
fn active(game:&Arcade,id:&str)->Result<()>{
    if !game.poses.contains_key(id)||game.sdk.as_ref().is_some_and(|s|!s.members.contains_key(id)){
        return Err(format!("no live actor {id}"))
    }
    Ok(())
}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Intervention{
    pub tick:u32,pub changes:Value,pub before:String,pub after:String,
}
#[derive(Debug,Default,Deserialize)]
#[serde(default,rename_all="camelCase",deny_unknown_fields)]
struct Edit{
    gravity:Option<[f32;3]>,freeze:Option<Locks>,
    actors:BTreeMap<String,Value>,state:Option<Value>,
    components:BTreeMap<String,BTreeMap<String,Value>>,
    weather:Option<crate::climate::WeatherEdit>,
    camera:Option<Lens>,
}
impl Edit{
    fn apply(self,game:&mut Arcade,stage:&Stage)->Result<()>{
        if let Some(g)=self.gravity{game.physics.set_gravity(g)?}
        if let Some(locks)=self.freeze{locks.validate(game)?;game.locks=Some(locks)}
        if let Some(mut state)=self.state{
            if !state.is_object()||state.to_string().len()>65536{return Err("step state must be an object up to 64 KiB".into())}
            if let Some(s)=stage.plan.as_ref().and_then(|p|p.config.state_schema.as_ref()){
                s.check("state",&mut state)?;
            }
            game.state=state;
        }
        if let Some(c)=self.camera{c.validate()?;game.previous_camera=c.clone();game.camera=c;}
        if let Some(w)=self.weather{game.set_weather(stage,w)?;}
        for (id,changes)in self.actors{
            active(game,&id)?;
            game.edit_actor(&id,changes)?;
        }
        for (id,fields)in self.components{
            active(game,&id)?;
            let store=game.sdk.as_mut().ok_or("components require the SDK")?;
            let config=&stage.plan.as_ref().ok_or("missing SDK plan")?.config;
            let member=store.members.get_mut(&id).ok_or("no such member")?;
            for (name,mut v)in fields{
                let slot=member.components.get_mut(&name).ok_or_else(||format!("no '{name}' on {id}"))?;
                config.components.get(&name).ok_or("missing schema")?.check(&name,&mut v)?;
                *slot=v;
            }
        }
        game.physics.validate()?;
        Ok(())
    }
}
impl Run{
    pub fn interventions(&self)->&[Intervention]{&self.edits}
    // Only the native journal loader installs trusted, previously validated rows.
    pub fn trust_edits(&mut self,edits:Vec<Intervention>)->Result<()>{
        if self.state.tick!=0||!self.edits.is_empty()||edits.len()>128||
            edits.windows(2).any(|p|p[1].tick<p[0].tick)||edits.iter().any(|e|e.tick>self.initial.limit){
            return Err("invalid intervention journal".into())
        }
        self.edits=edits;Ok(())
    }
    fn edit_candidate(&self,changes:&Value)->Result<(Arcade,String)>{
        let mut game=self.state.play.clone().ok_or("experiments require game.play")?;
        let stage=self.nav.stage.as_ref().ok_or("no active stage")?;
        if changes.as_object().is_none_or(|o|o.is_empty()||o.values().any(Value::is_null))||changes.to_string().len()>65536{
            return Err("expected intervention changes up to 64 KiB".into())
        }
        let change:Edit=serde_json::from_value(changes.clone()).map_err(|e|e.to_string())?;
        change.apply(&mut game,stage)?;
        let mut sample=self.state.clone();sample.play=Some(game);
        sample.invariant()?;
        let after=sample.digest();
        Ok((sample.play.unwrap(),after))
    }
    fn install_edit(&mut self,game:Arcade,idx:usize){
        self.state.play=Some(game);
        self.events.push(Event::new(self.state.tick,"experiment.applied",None,None,None,
            &json!({"index":idx,"before":self.edits[idx].before,"after":self.edits[idx].after}).to_string()));
    }
    pub fn intervene(&mut self,changes:Value)->Result<Intervention>{
        let tick=self.state.tick;
        if tick!=self.horizon||self.paused_error.is_some()||self.state.result.is_some(){return Err("fork at an active tip before intervening".into())}
        if self.edits.len()>=128{return Err("at most 128 interventions".into())}
        let before=self.state.digest();
        let (game,after)=self.edit_candidate(&changes)?;
        if before==after{return Err("intervention makes no change".into())}
        let edit=Intervention{tick,changes,before,after};
        self.edits.push(edit.clone());self.install_edit(game,self.edits.len()-1);
        self.cache.retain(|s|s.state.tick<tick);
        Ok(edit)
    }
    pub(super) fn cross_edits(&mut self)->Result<()>{
        if self.edits.is_empty(){return Ok(())}
        let i=self.edits.partition_point(|e|e.tick<self.state.tick);
        for j in i..self.edits.len(){
            let e=&self.edits[j];if e.tick!=self.state.tick{break}
            if self.state.digest()!=e.before{return Err("pre-intervention digest mismatch".into())}
            let (game,after)=self.edit_candidate(&e.changes)?;
            if e.after!=after{return Err("post-intervention digest mismatch".into())}
            self.install_edit(game,j);
        }
        Ok(())
    }
}
