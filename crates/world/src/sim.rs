//! Fixed-step simulation. All actions for a tick are validated before the single authoritative write phase.
use crate::*;
use serde::{Serialize,Deserialize};
use serde_json::{json,Value};

pub const PLAYER_NONE:u8 = 255;
pub fn mix(mut x:u32)->u32{x^=x>>16;x=x.wrapping_mul(0x7feb352d);x^=x>>15;x=x.wrapping_mul(0x846ca68b);x^(x>>16)}

#[derive(Clone,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum Action{#[default] Input}
impl Action {pub fn name(&self)->&'static str{match self{Self::Input=>"input"}}}

#[derive(Clone,Debug,Default,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="camelCase",from="Written")]
pub struct Command{
 pub action:Action,pub seat:u8,
 #[serde(skip_serializing_if="Value::is_null")]pub input:Value,
 pub id:String,pub tick:u32,
}
/// A command as it is read.
#[derive(Default,Deserialize)]
#[serde(rename_all="camelCase",default,deny_unknown_fields)]
struct Written{
 action:Action,seat:u8,input:Value,id:String,tick:u32,
 #[serde(rename="groups",alias="controlledSeats",alias="target",alias="point",alias="facing",alias="entity",alias="append")]
 _removed:Removed,
}
impl From<Written> for Command{
 fn from(w:Written)->Self{Self{action:w.action,seat:w.seat,input:w.input,id:w.id,tick:w.tick}}
}
/// The fields of commands that no longer exist. Every command had some of them, so they
/// tell a recording of an older engine. It cannot play here even without them: the identity
/// of the simulation and the state that the digest covers changed as well.
#[derive(Default)]
struct Removed;
impl<'de> Deserialize<'de> for Removed{
 fn deserialize<D:serde::Deserializer<'de>>(_:D)->std::result::Result<Self,D::Error>{
    Err(serde::de::Error::custom("incompatible_recording: an older engine version made it, with command fields that no longer exist. Record it again with this version"))
 }
}

#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
pub struct MatchEnd {pub winner:Option<u8>,pub reason:String,pub tick:u32,pub active:Vec<usize>}
#[derive(Debug,Clone,Serialize,Deserialize)]
#[serde(rename_all="camelCase")]
pub struct Event {
 pub tick:u32,pub kind:String,
 #[serde(default,skip_serializing_if="String::is_empty")] pub detail:String,
}
impl Event{
 pub fn new(tick:u32,kind:&str,detail:&str)->Self {
    Self{tick,kind:kind.into(),detail:detail.into()}
 }
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
pub struct State{
 pub tick:u32,pub limit:u32,pub seed:u32,pub player:u8,
 pub result:Option<MatchEnd>,
 #[serde(default,skip_serializing_if="Option::is_none")]pub play:Option<Arcade>,
 pub orders:u32,
}
#[derive(Default)]
pub struct Scratch{
 pub(crate) profile:crate::sdk::Profiler,
 pub(crate) clock:Option<fn()->f64>,pub(crate) elapsed:[f64;7],
}

impl Scratch{
   #[inline] pub(crate) fn measure(&mut self,slot:usize){
      if let Some(now)=self.clock{self.elapsed[slot]=now()}
   }
}
impl State{
 pub fn start(p:&Project,nav:&Navigation,seed:u32,player:u8)->Result<Self>{
    let config=p.game.play.as_ref().ok_or("project requires game.play")?;
    if player!=PLAYER_NONE&&player!=0{return Err("unknown seat".into())}
    let stage=nav.stage.as_deref().ok_or("missing game stage")?;
    let play=Some(Arcade::start_with_seed(p,stage,config,seed)?);
    Ok(Self{play,tick:0,limit:p.game.tick_limit,seed,player:0,result:None,orders:0})
 }
 pub fn active(&self)->Vec<usize>{vec![1]}
 pub fn digest(&self)->String{crate::digest(&self.text().expect("serializable state"))}
 /// The digest of each of `states`, on all threads of the world.
 pub fn digests(states:&[Self])->Vec<String>{crate::parallel::par_map_indexed(states,2,|_,s|s.digest())}
 pub(crate) fn text(&self)->serde_json::Result<Vec<u8>>{crate::physics::text(self)}
 pub fn invariant(&self)->Result<()>{
    if let Some(game)=&self.play{
        game.camera.validate()?;
        for rt in game.render_targets.values(){rt.validate()?;}
        game.physics.validate()?;
        game.decals.validate()?;
        game.bends.validate()?;
        game.validate_gpu_params()?;
        if let Some(c)=&game.cutscene{c.validate()?;}
    }
    Ok(())
 }
 pub fn summary(&self)->Value{
    if let Some(game)=&self.play{return json!({"tick":self.tick,"seed":self.seed,"seat":0,"limit":self.limit,"outcome":self.result,"orders":self.orders,
         "play":{"actors":game.poses.len(),"bodies":game.physics.len(),"state":game.state,"camera":game.camera,"ui":game.ui}})}
    json!({"tick":self.tick,"limit":self.limit,"seed":self.seed,"seat":self.player,"outcome":self.result,"orders":self.orders})
 }
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
pub struct Receipt{pub tick:u32,pub id:String,pub accepted:bool,pub reason:String}
#[derive(Default)]
pub struct Step {pub events:Vec<Event>,pub receipts:Vec<Receipt>,
 /// The sections that the game wants stored. See `Run::take_progress`.
 pub progress:Option<Value>}

impl State {
 /// All fallible script calls and input planning precede the commit barrier.
 pub fn step(&mut self,commands:&[Command],nav:&Navigation,rules:&mut impl OrderPolicy,temp:&mut Scratch)->Result<Step>{
    self.do_step(commands,nav,rules,temp,false,false)
 }
 /// Only the engine's own rules may take a typed reply. An OrderPolicy
 /// supplied to State::step can inspect or change the complete JSON reply.
 pub(crate) fn step_live(&mut self,commands:&[Command],nav:&Navigation,rules:&mut Rules,temp:&mut Scratch)->Result<Step>{
    self.do_step(commands,nav,rules,temp,false,true)
 }
 /// Only for a private copy owned by a level transaction. On any error
 /// the caller must discard it. Public step keeps its original write set.
 pub(crate) fn step_staged(&mut self,commands:&[Command],nav:&Navigation,rules:&mut Rules,temp:&mut Scratch)->Result<Step>{
    self.do_step(commands,nav,rules,temp,true,true)
 }
 fn do_step(&mut self,commands:&[Command],nav:&Navigation,rules:&mut impl OrderPolicy,temp:&mut Scratch,staged:bool,live:bool)->Result<Step>{
    if self.result.is_some(){return Err("match_finished".into())}
    temp.elapsed=[0.;7];
    temp.measure(0);
    let play=if staged{self.play.take()}else{self.play.clone()}.ok_or("missing play state")?;
    self.script_tick(play,commands,nav,rules,temp,live)
 }
}
