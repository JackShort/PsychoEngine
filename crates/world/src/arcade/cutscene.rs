//! A sequence of `game.play.sequences` that the game started. It is part of the state, and the
//! camera it shows is `play.camera`, so whoever draws the world shows it without knowing of it.
//! A command takes effect at the start of the next tick, before the scripts run.
use super::*;
use crate::{cutscene::{MAX_CUES_PER_FRAME,Program,Writes},sequence::aim::{self,Sight,Trail}};

/// Ten seconds.
pub const MAX_BLEND:u32=600;
/// So many ticks before a cut the streamed world around the next shot starts to load.
const AHEAD:u32=180;
/// Sounds of a sequence that can be stopped again. More at once play untracked.
const VOICES:usize=16;

fn normal()->f64{1.}
fn is_normal(v:&f64)->bool{*v==1.}
fn no(v:&bool)->bool{!*v}
fn none(v:&u32)->bool{*v==0}

/// Of the picture, the next shot and the sequence that starts next.
pub const MAX_PLACES:usize=3;

/// Whether and how the player may skip.
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
#[serde(untagged)]
pub enum Skip{
    /// By the command alone, if true.
    Command(bool),
    /// By this control as well. It also works while the input is held back.
    Control(String),
}
impl Default for Skip{fn default()->Self{Self::Command(false)}}
impl Skip{fn allowed(&self)->bool{*self!=Self::Command(false)}}
/// How many of the seats must press the control of `skip`.
#[derive(Debug,Clone,Copy,Default,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="lowercase")]
pub enum SkipBy{#[default]One,Majority,All}
impl SkipBy{
    fn one(&self)->bool{*self==Self::One}
    /// Nobody can't agree to anything, so it is never less than one.
    fn needed(self,seats:usize)->usize{match self{Self::One=>1,Self::Majority=>seats/2+1,Self::All=>seats.max(1)}}
}

/// How a sequence is played. The blends count in ticks.
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct Options{
    #[serde(default="normal",skip_serializing_if="is_normal")]pub speed:f64,
    #[serde(default,skip_serializing_if="none")]pub blend_in:u32,
    #[serde(default,skip_serializing_if="none")]pub blend_out:u32,
    /// Scripts and plugins see no controls while it plays.
    #[serde(default,skip_serializing_if="no")]pub hold_input:bool,
    #[serde(default)]pub skip:Skip,
    #[serde(default,skip_serializing_if="SkipBy::one")]pub skip_by:SkipBy,
    /// Start so many ticks later. A streamed world loads around the first shot meanwhile.
    #[serde(default,skip_serializing_if="none")]pub prepare:u32,
}
impl Options{
    fn validate(&self)->Result<()>{
        if !(0.05..=8.).contains(&self.speed){return Err("sequence speed must be 0.05 to 8".into())}
        if self.blend_in>MAX_BLEND||self.blend_out>MAX_BLEND{return Err(format!("sequence blendIn and blendOut are 0 to {MAX_BLEND} ticks"))}
        if self.prepare>MAX_BLEND{return Err(format!("sequence prepare is 0 to {MAX_BLEND} ticks"))}
        if let Skip::Control(name)=&self.skip && !valid_id(name){return Err("sequence skip must be true, false or the name of a control".into())}
        if self.vote().is_none()&&!self.skip_by.one(){return Err("sequence skipBy needs a control to vote with, so skip must be its name".into())}
        Ok(())
    }
    /// The control that gives a vote, if one seat alone can't skip.
    fn vote(&self)->Option<&str>{match &self.skip{Skip::Control(key) if !self.skip_by.one()=>Some(key),_=>None}}
}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct Playing{
    pub name:String,
    /// The tick that shows the first frame.
    pub began:u32,
    pub options:Options,
    /// Where the blend starts, if another sequence was on screen. The game's camera otherwise.
    #[serde(default,skip_serializing_if="Option::is_none")]pub from:Option<Lens>,
    /// What the camera of the shot keeps from the ticks before.
    #[serde(default,skip_serializing_if="Option::is_none")]pub trail:Option<Trail>,
    /// The seats that a person has taken, as the host or the player last named them for a vote.
    #[serde(default,skip_serializing_if="Option::is_none")]pub voters:Option<Vec<u8>>,
    /// Those of them that want to skip.
    #[serde(default,skip_serializing_if="Vec::is_empty")]pub votes:Vec<u8>,
}
impl Playing{
    /// Without a word from the host only the first seat counts.
    fn voters(&self)->&[u8]{self.voters.as_deref().unwrap_or(&[0])}
    /// The seats that count from now on. A vote of one that left goes with it.
    fn hear(&mut self,voters:Option<Vec<u8>>){
        let Some(voters)=voters.filter(|_|self.options.vote().is_some()) else{return};
        self.votes.retain(|seat|voters.contains(seat));
        self.voters=Some(voters);
    }
    /// A vote stays until the end or until its seat leaves. Returns whether there are enough.
    fn count(&mut self,pressed:Vec<u8>)->bool{
        let mut votes=std::mem::take(&mut self.votes);
        votes.extend(pressed);
        votes.sort_unstable();
        votes.dedup();
        votes.retain(|seat|self.voters().contains(seat));
        self.votes=votes;
        self.votes.len()>=self.options.skip_by.needed(self.voters().len())
    }
}
/// The way back to the game's camera.
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct Leaving{pub since:u32,pub ticks:u32,pub from:Lens}
/// The game's own cameras while a sequence covers them.
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct Own{pub camera:Lens,#[serde(default,skip_serializing_if="Vec::is_empty")]pub views:Vec<SeatView>}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase")]
pub enum Request{Skip,Stop}
/// A sequence that starts at the tick `at`.
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct Next{pub name:String,pub at:u32,pub options:Options}

#[derive(Debug,Clone,Default,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct Cutscene{
    #[serde(default,skip_serializing_if="Option::is_none")]pub playing:Option<Playing>,
    #[serde(default,skip_serializing_if="Option::is_none")]pub leaving:Option<Leaving>,
    #[serde(default,skip_serializing_if="Option::is_none")]pub own:Option<Own>,
    #[serde(default,skip_serializing_if="Option::is_none")]pub request:Option<Request>,
    #[serde(default,skip_serializing_if="Option::is_none")]pub next:Option<Next>,
    /// Where the pictures of now and of soon stand. A streamed world is loaded there as well.
    #[serde(default,skip_serializing_if="Vec::is_empty")]pub places:Vec<[f32;3]>,
    /// The actors that wear a pose of the shot on screen, in order. The next shot takes it off.
    #[serde(default,skip_serializing_if="Vec::is_empty")]pub posed:Vec<String>,
}
impl Cutscene{
    fn idle(&self)->bool{
        self.playing.is_none()&&self.leaving.is_none()&&self.own.is_none()&&self.request.is_none()&&self.next.is_none()&&self.posed.is_empty()
    }
    pub fn validate(&self)->Result<()>{
        let named=|name:&str,options:&Options|if valid_id(name){options.validate()}else{Err("invalid sequence name".into())};
        if let Some(p)=&self.playing{named(&p.name,&p.options)?}
        if let Some(n)=&self.next{named(&n.name,&n.options)?}
        if let Some(t)=self.playing.as_ref().and_then(|p|p.trail.as_ref()){t.validate()?}
        let rising=|list:&[u8]|list.is_sorted_by(|a,b|a<b);
        if self.playing.as_ref().is_some_and(|p|!rising(p.voters())||!rising(&p.votes)||p.votes.iter().any(|s|!p.voters().contains(s))){return Err("invalid votes to skip a sequence".into())}
        if self.places.len()>MAX_PLACES||self.places.iter().flatten().any(|v|!v.is_finite()||v.abs()>200_000.){return Err("invalid places of a sequence".into())}
        if !self.posed.is_sorted_by(|a,b|a<b)||!self.posed.iter().all(|id|valid_id(id)){return Err("invalid posed actors of a sequence".into())}
        if self.leaving.as_ref().is_some_and(|l|l.ticks>MAX_BLEND){return Err("invalid blend out of a sequence".into())}
        let lenses=self.playing.iter().filter_map(|p|p.from.as_ref()).chain(self.leaving.iter().map(|l|&l.from));
        lenses.chain(self.own.iter().map(|o|&o.camera)).try_for_each(Lens::validate)
    }
    /// The same in the next level. `fresh` is the camera there, if the old one stays behind.
    pub(crate) fn carried(&self,fresh:Option<&Lens>,place:impl FnMut(&mut [f32;3])->Result<()>)->Result<Self>{
        let mut next=self.clone();
        next.shift(place)?;
        // As in a film, the horizon starts anew where a level does.
        if let Some(t)=next.playing.as_mut().and_then(|p|p.trail.as_mut()){(t.horizon,t.fit)=(None,None)}
        if let Some(p)=&mut next.playing{p.votes.clear()}
        if let (Some(own),Some(camera))=(&mut next.own,fresh){*own=Own{camera:camera.clone(),views:vec![]}}
        Ok(next)
    }
    /// Move all places along, if the origin of the world moves.
    pub(crate) fn shift(&mut self,mut place:impl FnMut(&mut [f32;3])->Result<()>)->Result<()>{
        let lenses=self.playing.iter_mut().filter_map(|p|p.from.as_mut()).chain(self.leaving.iter_mut().map(|l|&mut l.from));
        for lens in lenses.chain(self.own.iter_mut().map(|o|&mut o.camera)){
            place(&mut lens.eye)?;
            place(&mut lens.target)?;
            for s in lens.arm.iter_mut().flat_map(|arm|arm.subjects.iter_mut()){
                let mut at=[s[0],s[1],s[2]];
                place(&mut at)?;
                s[..3].copy_from_slice(&at);
            }
            for at in lens.film_lights.iter_mut().flat_map(|cue|cue.places()){place(at)?}
        }
        for at in &mut self.places{place(at)?}
        for at in self.playing.iter_mut().filter_map(|p|p.trail.as_mut()).flat_map(Trail::places){place(at)?}
        for v in self.own.iter_mut().flat_map(|o|&mut o.views){
            place(&mut v.eye)?;
            place(&mut v.target)?;
            v.cut=true;
        }
        Ok(())
    }
}
/// What a script asks for: `{play:"name",...}`, `{skip:true}` or `{stop:true}`.
#[derive(Debug,Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub(super) struct Order{
    play:Option<String>,#[serde(default)]stop:bool,
    speed:Option<f64>,#[serde(default)]blend_in:u32,#[serde(default)]blend_out:u32,#[serde(default)]hold_input:bool,#[serde(default)]skip:Skip,#[serde(default)]skip_by:SkipBy,#[serde(default)]prepare:u32,
}
enum Wish{Play(String,Options),Ask(Request)}
impl Order{
    fn read(self,stage:&Stage)->Result<Wish>{
        Ok(match self{
            Order{play:Some(name),stop:false,speed,blend_in,blend_out,hold_input,skip,skip_by,prepare}=>{
                if !stage.sequences.contains_key(&name){return Err(format!("sequence: play.sequences has no {name}"))}
                let options=Options{speed:speed.unwrap_or(1.),blend_in,blend_out,hold_input,skip,skip_by,prepare};
                options.validate()?;
                Wish::Play(name,options)
            }
            Order{play:None,stop,speed:None,blend_in:0,blend_out:0,hold_input:false,skip:Skip::Command(skip),skip_by:SkipBy::One,prepare:0} if stop!=skip=>
                Wish::Ask(if stop{Request::Stop}else{Request::Skip}),
            _=>return Err("sequence takes {play:\"name\",speed,blendIn,blendOut,holdInput,skip,skipBy,prepare}, {skip:true} or {stop:true}".into()),
        })
    }
}
/// Whether an order can be carried out. A later one in the same tick takes its place, so that each
/// is checked when it is given.
pub(crate) fn check_sequence(stage:&Stage,order:&Value)->Result<()>{
    Order::deserialize(order).map_err(|e|format!("sequence: {e}"))?.read(stage).map(|_|())
}
/// What the sequence does in this tick beside its picture.
#[derive(Default)]
pub(super) struct Due{
    /// Scripts see no controls in this tick.
    pub holds:bool,
    /// The control that ended a sequence which held the input back. Its press was for that.
    pub spent:Option<String>,
    pub triggers:Vec<crate::params::FiredTrigger>,
    /// For the scripts, in order.
    pub events:Vec<Value>,
    pub sounds:Vec<Value>,
    writes:Writes,
    /// How the shot on screen poses its actors. `None` leaves all as they are.
    poses:Option<BTreeMap<String,crate::visual::film::Pose>>,
    snap:bool,cut:bool,cut_actors:Vec<String>,
}
/// What was held in the last tick, and what came with this one beside the controls.
pub(super) struct Before<'a>{
    pub flat:&'a BTreeMap<String,i16>,
    /// By seat, if this tick brought new controls that way.
    pub seats:Option<BTreeMap<u8,BTreeMap<String,i16>>>,
    pub xr:Option<&'a XrState>,
    /// The seats that may vote from now on.
    pub voters:Option<Vec<u8>>,
}
/// The controls as the players hold them, see [`Arcade::hold_input`].
pub(super) struct Held{flat:BTreeMap<String,i16>,seats:BTreeMap<u8,BTreeMap<String,i16>>}
fn ease(t:f32)->f32{let t=t.clamp(0.,1.);t*t*(3.-2.*t)}
fn voice(i:usize)->String{format!("sequence.{i}")}
fn note(due:&mut Due,step:&mut Step,tick:u32,kind:&str,mut row:Value){
    step.events.push(Event::new(tick,&format!("sequence.{kind}"),&row.to_string()));
    row["type"]=json!(kind);
    due.events.push(row);
}
/// Go back to the game's camera, over some ticks or with a cut.
fn leave(c:&mut Cutscene,due:&mut Due,tick:u32,ticks:u32,from:Option<Lens>){
    match from.filter(|v|ticks>0&&v.validate().is_ok()){
        Some(from)=>c.leaving=Some(Leaving{since:tick,ticks,from}),
        None=>due.cut=true,
    }
}

impl Arcade{
    /// Where a bone of an actor's model is after this tick, from its own axes to the world.
    pub(crate) fn bone(&self,stage:&Stage,tick:u32,id:&str,node:&str)->Option<glam::Mat4>{
        let found=physics::animated::query_bone(stage,&self.physics,&self.poses,tick,&Default::default(),id,node);
        found.ok().flatten().map(|b|glam::Mat4::from_cols_array(&b.matrix))
    }
    /// Ask something of a sequence about the world as it is after this tick.
    fn see<R>(&self,stage:&Stage,tick:u32,trail:Option<&Trail>,ask:impl FnOnce(&Sight)->R)->R{
        // A slot of a pool that is free isn't there.
        let free=|id:&str|self.sdk.as_ref().is_some_and(|s|!s.members.contains_key(id));
        let pose=|id:&str|self.poses.get(id).filter(|_|!free(id)).map(|p|aim::matrix(p.scale,p.rotation,p.translation));
        let bone=|id:&str,node:&str|if free(id){None}else{self.bone(stage,tick,id,node)};
        ask(&Sight{pose:&pose,bone:&bone,shift:stage.frame_shift.into(),ground:Some(&stage.terrain),grade:stage.grade,trail})
    }
    fn sounding(&self,i:usize)->bool{self.sounds.get(&voice(i)).is_some_and(|v|!v.ended())}
    fn hush_sequence(&self,due:&mut Due){
        due.sounds.extend((0..VOICES).filter(|i|self.sounding(*i)).map(|i|json!({"instance":voice(i),"action":"stop"})));
    }
    /// Everything of the tick that comes before the scripts: commands, time, triggers, markers,
    /// sounds, parameters and the end.
    pub(super) fn advance_cutscene(&mut self,stage:&Stage,tick:u32,mut before:Before,step:&mut Step)->Result<Due>{
        let mut due=Due::default();
        let Some(mut c)=self.cutscene.take() else{return Ok(due)};
        if self.locks.as_ref().is_some_and(|l|l.has("scripts")){
            // The game stands still, and so does the sequence.
            if let Some(p)=&mut c.playing{
                p.began+=1;
                due.holds=p.options.hold_input;
                p.hear(before.voters);
            }
            if let Some(l)=&mut c.leaving{l.since+=1}
            if let Some(n)=&mut c.next{n.at+=1}
            self.cutscene=Some(c);
            return Ok(due)
        }
        due.poses=Some(BTreeMap::new());
        let shift=stage.frame_shift;
        let own=c.own.as_ref().map_or_else(||self.camera.clone(),|o|o.camera.clone());
        let request=c.request.take();
        if request==Some(Request::Stop){c.next=None}
        let next=c.next.take_if(|n|n.at<=tick);
        let gone=c.playing.as_ref().is_some_and(|p|!stage.sequences.contains_key(&p.name));
        if (gone||next.is_some()||request==Some(Request::Stop)) && let Some(p)=c.playing.take(){
            let at=stage.sequences.get(&p.name).map(|s|(s,s.frame(tick.saturating_sub(p.began),p.options.speed).min(s.end())));
            note(&mut due,step,tick,"stop",json!({"name":p.name,"frame":at.as_ref().map(|v|v.1)}));
            self.hush_sequence(&mut due);
            leave(&mut c,&mut due,tick,p.options.blend_out,at.map(|(s,t)|self.see(stage,tick-1,p.trail.as_ref(),|v|s.lens(t,&own,v))));
        }
        let mut skip=request==Some(Request::Skip);
        // A live edit may have taken the sequence away since the command.
        if let Some(Next{name,options,..})=next && stage.sequences.contains_key(&name){
            let from=c.own.is_some().then(||Lens{cut:false,..self.camera.clone()});
            (c.leaving,due.cut)=(None,false);
            note(&mut due,step,tick,"start",json!({"name":name,"frame":0}));
            c.playing=Some(Playing{name,began:tick,options,from,trail:None,voters:None,votes:vec![]});
        }
        if let Some(p)=&mut c.playing{
            p.hear(before.voters.take());
            if let Skip::Control(key)=&p.options.skip{
                let pressed=self.pressed_by(key,&before);
                due.spent=(p.options.hold_input&&!pressed.is_empty()).then(||key.clone());
                skip|=if p.options.skip_by.one(){!pressed.is_empty()}else{p.count(pressed)};
            }
        }
        if let Some(p)=&c.playing{
            let program=&stage.sequences[&p.name];
            let (name,speed)=(p.name.clone(),p.options.speed);
            skip&=p.options.skip.allowed();
            let after=if tick<=p.began{-1.}else{program.frame(tick-1-p.began,speed)};
            let now=program.frame(tick.saturating_sub(p.began),speed);
            let ends=skip||now>=program.end();
            let to=if ends{program.end()}else{now};
            if skip{
                note(&mut due,step,tick,"skip",json!({"name":name,"frame":now.min(to)}));
                self.hush_sequence(&mut due);
            }
            // Every shot that is over writes its last frame, so a skip leaves the same values.
            let (first,last)=(program.shot(after.max(0.)),program.shot(to));
            for i in first..=last{
                let t=if i<last||ends{f64::from(program.sequence.shots[i].range[1])}else{to};
                program.write(i,t,&stage.param_specs,shift,&mut due.writes);
            }
            due.snap=skip||first!=last||tick<=p.began;
            // Unlike the rest a pose doesn't stay, so only what is on screen has one.
            if !ends{
                let rig=|id:&str|stage.animated_models.as_ref().ok()?.rig(id);
                due.poses=Some(program.poses(to,rig,shift));
            }
            let source=crate::params::ParamSource::Sequence;
            for (key,value) in &due.writes.params{self.params.set_typed(&stage.param_specs,key,value.clone(),source,tick)?}
            for t in program.triggers(after,to){
                let mut fired=self.params.fire(&stage.trigger_specs,&t.name,t.detail.clone(),source,tick)?;
                fired.skipped=skip&&f64::from(t.frame)>now;
                let mut row=json!({"source":fired.source,"count":fired.count,"detail":fired.detail});
                if fired.skipped{row["skipped"]=json!(true)}
                step.events.push(Event::new(tick,&format!("trigger.{}",fired.name),&row.to_string()));
                due.triggers.push(fired);
            }
            for m in program.markers(after,to){
                let mut row=json!({"name":name,"frame":m.frame,"label":m.label});
                // The player hasn't seen it.
                if skip&&f64::from(m.frame)>now{row["skipped"]=json!(true)}
                note(&mut due,step,tick,"marker",row);
            }
            if !skip{self.sequence_sounds(stage,program,after,to,&mut due)}
            due.holds=p.options.hold_input&&!ends;
            if !skip{due.spent=None}
            if ends{
                let ticks=if skip{0}else{p.options.blend_out};
                note(&mut due,step,tick,"end",json!({"name":name,"frame":program.sequence.end_frame(),"skipped":skip}));
                let last=self.see(stage,tick-1,p.trail.as_ref(),|v|program.lens(to,&own,v));
                c.playing=None;
                leave(&mut c,&mut due,tick,ticks,Some(last));
            }
        }
        if !c.idle(){self.cutscene=Some(c)}
        Ok(due)
    }
    /// The seats that pressed a control in this tick. Seats that share the plain controls have
    /// `P2` and so on in the name of theirs.
    fn pressed_by(&self,key:&str,before:&Before)->Vec<u8>{
        let edges=|now:&BTreeMap<String,i16>,old:Option<&BTreeMap<String,i16>>|{
            let new=|(name,v):&(&String,&i16)|**v!=0&&old.and_then(|m|m.get(*name)).is_none_or(|v|*v==0);
            now.iter().filter(new).filter_map(|(name,_)|crate::controls::seat_of(key,name)).collect::<Vec<_>>()
        };
        let mut seats:Vec<u8>=match &before.seats{
            Some(old)=>self.seat_controls.iter().filter(|(seat,now)|!edges(now,old.get(seat)).is_empty()).map(|(seat,_)|*seat).collect(),
            None=>edges(&self.controls,Some(before.flat)),
        };
        if self.controls.get(key).is_none_or(|v|*v==0){
            let mut maps:[serde_json::Map<String,Value>;3]=Default::default();
            let [held,pressed,released]=&mut maps;
            xr::merge_actions(self.xr.as_ref(),before.xr,held,pressed,released);
            if maps[1].contains_key(key){seats.push(0)}
        }
        seats
    }
    fn sequence_sounds(&self,stage:&Stage,program:&Program,after:f64,to:f64,due:&mut Due){
        let cues=program.cues(after,to);
        if cues.is_empty(){return}
        let mut free=(0..VOICES).filter(|i|!self.sounding(*i)).take(self.sounds.room());
        for cue in cues.iter().take(2*MAX_CUES_PER_FRAME){
            let mut row=json!({"cue":cue.cue,"gain":cue.gain});
            if let Some(bus)=&cue.bus{row["bus"]=json!(bus)}
            if let Some(at)=cue.at{row["at"]=json!((Vec3::from_array(at)+Vec3::from_array(stage.frame_shift)).to_array())}
            // A sound with a known length gets a name, so that a skip can stop it.
            match stage.audio.rate(&cue.cue,cue.pitch).and_then(|rate|Some((rate,free.next()?))){
                Some((rate,i))=>{row["instance"]=json!(voice(i));row["rate"]=json!(rate)}
                None if cue.pitch!=1.=>row["pitch"]=json!(cue.pitch),
                None=>{}
            }
            due.sounds.push(row);
        }
    }
    /// Take the controls away from scripts and plugins until `return_input`.
    pub(super) fn hold_input(&mut self)->Held{
        // Every seat stays, with nothing pressed.
        let seats=self.seat_controls.keys().map(|k|(*k,BTreeMap::new())).collect();
        self.subtick.clear();
        Held{flat:std::mem::take(&mut self.controls),seats:std::mem::replace(&mut self.seat_controls,seats)}
    }
    /// Let the control that skipped a sequence be one that was down before, for scripts.
    /// `before` has the controls of the last tick.
    pub(super) fn spend(&mut self,key:&str,before:&mut BTreeMap<String,i16>){
        let own=|name:&String|crate::controls::seat_of(key,name).is_some();
        before.extend(self.controls.iter().filter(|(name,v)|**v!=0&&own(name)).map(|(name,v)|(name.clone(),*v)));
        self.subtick.retain(|name,_|!own(name));
    }
    pub(super) fn return_input(&mut self,held:Held){(self.controls,self.seat_controls)=(held.flat,held.seats)}
    /// `None` if scripts see the controls. Otherwise whether they saw them in the tick before.
    pub(super) fn input_held(&self,tick:u32)->Option<bool>{
        let p=self.cutscene.as_ref()?.playing.as_ref().filter(|p|p.options.hold_input)?;
        Some(p.began>=tick)
    }
    /// The sequence sets this parameter, so what a script says of it doesn't count.
    pub(super) fn sequence_owns(&self,stage:&Stage,tick:u32,param:&str)->bool{
        let playing=self.cutscene.as_ref().and_then(|c|c.playing.as_ref());
        playing.and_then(|p|Some((p,stage.sequences.get(&p.name)?)))
            .is_some_and(|(p,s)|s.owns_param(s.frame(tick.saturating_sub(p.began),p.options.speed),param))
    }
    pub(super) fn light_cutscene(&mut self,stage:&Stage,due:&Due)->Result<()>{
        let light=&due.writes.light;
        if light.is_empty(){return Ok(())}
        let mut next=self.weather(stage).clone();
        crate::cutscene::shine(&mut next,light);
        next.validate()?;
        self.weather=Some(next);
        // A change that the game started goes on for all the rest.
        if let Some(b)=&mut self.weather_blend{
            crate::cutscene::shine(&mut b.from,light);
            crate::cutscene::shine(&mut b.target,light);
        }
        Ok(())
    }
    /// Lay the tracks of the actors over what the scripts changed.
    pub(super) fn move_cutscene(&self,due:&mut Due,actors:&mut BTreeMap<String,Change>){
        for (id,w) in std::mem::take(&mut due.writes.actors){
            // Another level, or a slot of a pool that is free.
            if self.poses.get(&id).is_none()||self.sdk.as_ref().is_some_and(|s|!s.members.contains_key(&id)){continue}
            if due.snap{due.cut_actors.push(id.clone())}
            let c=actors.entry(id).or_default();
            if w.translation.is_some()||w.rotation.is_some(){c.navigate=None;c.snap|=due.snap}
            macro_rules! lay{($($n:ident),+)=>{$(if w.$n.is_some(){c.$n=w.$n})+};}
            lay!(translation,rotation,scale,tint,emission,opacity,clip,seconds);
        }
    }
    /// Lay the poses of the shot over the actors, and take off those of the shot before.
    pub(super) fn pose_cutscene(&mut self,due:&mut Due,locks:&crate::Locks){
        let (Some(mut poses),Some(c))=(due.poses.take(),&mut self.cutscene) else{return};
        // Who stands still keeps the pose until time goes on.
        let still=|id:&str|locks.has("animation")||locks.actors.contains(id);
        let mut posed=vec![];
        for id in std::mem::take(&mut c.posed){
            let Some(actor)=self.poses.get_mut(&id) else{continue};
            if still(&id){
                posed.push(id);
            }else if !poses.contains_key(&id){
                actor.staged=None;
            }
        }
        poses.retain(|id,_|!still(id)&&self.sdk.as_ref().is_none_or(|s|s.members.contains_key(id)));
        for (id,pose) in poses{
            let Some(actor)=self.poses.get_mut(&id) else{continue};
            actor.staged=Some(Box::new(pose));
            posed.push(id);
        }
        posed.sort_unstable();
        c.posed=posed;
    }
    /// What a new shot shows of an actor doesn't blend with what the last one showed.
    pub(super) fn cut_actors(&mut self,due:&Due){
        for id in &due.cut_actors{
            if let (Some(now),Some(old))=(self.poses.get(id),self.previous.get_mut(id)){
                (old.scale,old.tint,old.emission,old.opacity,old.seconds)=(now.scale,now.tint,now.emission,now.opacity,now.seconds);
                old.clip.clone_from(&now.clip);
                old.staged.clone_from(&now.staged);
            }
        }
    }
    /// Note where the pictures of now and of soon stand, for a streamed world to load.
    pub(crate) fn place_cutscene(&mut self,stage:&Stage,tick:u32){
        let Some(mut c)=self.cutscene.take() else{return};
        c.places.clear();
        if c.playing.is_some()||c.leaving.is_some(){c.places.push(self.camera.eye)}
        let own=c.own.as_ref().map_or(&self.camera,|o|&o.camera);
        let soon=c.playing.as_ref().and_then(|p|{
            let s=stage.sequences.get(&p.name)?;
            let now=tick.saturating_sub(p.began);
            let cut=s.next_cut(s.frame(now,p.options.speed))?;
            (s.frame(now+AHEAD,p.options.speed)>=cut).then(||self.see(stage,tick,None,|v|s.place(cut,own,v)))
        });
        let first=c.next.as_ref().and_then(|n|{let s=stage.sequences.get(&n.name)?;Some(self.see(stage,tick,None,|v|s.place(0.,own,v)))});
        c.places.extend(soon.into_iter().chain(first));
        self.cutscene=Some(c);
    }
    /// The game's own camera, whatever is on screen.
    pub(crate) fn own_camera(&self)->&Lens{
        self.cutscene.as_ref().and_then(|c|c.own.as_ref()).map_or(&self.camera,|o|&o.camera)
    }
    /// Give the game its own cameras back for the time in which its script changes them.
    pub(super) fn uncover(&mut self)->bool{
        let Some(own)=self.cutscene.as_mut().and_then(|c|c.own.take()) else{return false};
        self.camera=own.camera;
        self.views=own.views;
        true
    }
    /// Show the sequence in place of the game's cameras.
    pub(super) fn cover(&mut self,stage:&Stage,tick:u32,covered:bool,due:&Due){
        let Some(mut c)=self.cutscene.take() else{return self.reveal(covered,due.cut)};
        if c.leaving.as_ref().is_some_and(|l|tick.saturating_sub(l.since)>=l.ticks){c.leaving=None}
        let shown=if let Some((p,program))=c.playing.as_ref().and_then(|p|Some((p,stage.sequences.get(&p.name)?))){
            let k=tick.saturating_sub(p.began);
            let t=program.frame(k,p.options.speed);
            let mut lens=self.see(stage,tick,p.trail.as_ref(),|v|program.lens(t,&self.camera,v));
            let changes=k>0&&program.shot(program.frame(k-1,p.options.speed))!=program.shot(t);
            // Several pictures side by side can't turn into one.
            let blend=if self.views.is_empty()||p.from.is_some(){p.options.blend_in}else{0};
            if k<blend{
                let from=p.from.as_ref().unwrap_or(&self.camera);
                let from=&crate::cutscene::alike(from.clone(),&lens,stage.grade);
                lens=crate::cutscene::alike(lens,from,stage.grade).interpolated(from,ease((k+1) as f32/(blend+1) as f32));
                lens.cut=changes||p.from.is_none()&&from.cut;
            }else{
                // What the camera follows may jump, or come and go.
                let old=&self.previous_camera;
                let jumps=program.bound(t)&&seats::leaped([old.eye,old.target],[lens.eye,lens.target]);
                lens.cut=changes||k==0||jumps;
            }
            Some(lens)
        }else{
            c.leaving.as_ref().map(|l|{
                let k=tick.saturating_sub(l.since);
                let own=crate::cutscene::alike(Lens{cut:false,..self.camera.clone()},&l.from,stage.grade);
                Lens{cut:self.camera.cut,..own.interpolated(&crate::cutscene::alike(l.from.clone(),&own,stage.grade),ease((k+1) as f32/(l.ticks+1) as f32))}
            })
        };
        match shown{
            Some(lens)=>{
                // The way between two cameras that are fine may lead through one that isn't.
                let lens=if lens.validate().is_ok(){lens}else{Lens{cut:false,..self.previous_camera.clone()}};
                c.own=Some(Own{camera:std::mem::replace(&mut self.camera,lens),views:std::mem::take(&mut self.views)});
                self.previous_views.clear();
            }
            None=>self.reveal(covered,due.cut),
        }
        if !c.idle(){self.cutscene=Some(c)}
    }
    /// What the picture follows or keeps in focus has moved since `cover`, so look again.
    pub(super) fn aim(&mut self,stage:&Stage,tick:u32,due:&Due){
        let playing=self.cutscene.as_ref().and_then(|c|c.playing.as_ref());
        let Some((p,program))=playing.and_then(|p|Some((p,stage.sequences.get(&p.name)?))) else{return};
        let t=program.frame(tick.saturating_sub(p.began),p.options.speed);
        if !program.bound(t)&&!program.trails(t)&&p.trail.is_none(){return}
        let trail=self.see(stage,tick,None,|v|program.trail(t,p.trail.as_ref(),p.options.speed,self.own_camera(),v));
        if let Some(p)=self.cutscene.as_mut().and_then(|c|c.playing.as_mut()){p.trail=trail}
        let covered=self.uncover();
        self.cover(stage,tick,covered,due);
    }
    fn reveal(&mut self,covered:bool,cut:bool){
        if !covered{return}
        let (now,old)=(&self.camera,&self.previous_camera);
        let leap=seats::leaped([old.eye,old.target],[now.eye,now.target]);
        self.camera.cut|=cut||leap;
        for v in &mut self.views{v.cut=true}
    }
    pub(super) fn request_cutscene(&mut self,stage:&Stage,tick:u32,order:Order)->Result<()>{
        let request=match order.read(stage)?{
            Wish::Play(name,options)=>{
                self.cutscene.get_or_insert_default().next=Some(Next{name,at:tick+1+options.prepare,options});
                return Ok(())
            }
            Wish::Ask(request)=>request,
        };
        // Nothing plays that a skip or a stop could reach.
        let reached=|c:&Cutscene|c.playing.is_some()||c.next.is_some()&&request==Request::Stop;
        if !self.cutscene.as_deref().is_some_and(reached){return Ok(())}
        self.cutscene.get_or_insert_default().request=Some(request);
        Ok(())
    }
    /// The control that seats vote with in the tick `next`, and the seats that were named
    /// for it so far.
    pub(crate) fn vote(&self,next:u32)->Option<(&str,Option<&[u8]>)>{
        let c=self.cutscene.as_ref()?;
        let frozen=self.locks.as_ref().is_some_and(|l|l.has("scripts"));
        if let Some(n)=c.next.as_ref().filter(|n|n.at<=next&&!frozen){return n.options.vote().map(|key|(key,None))}
        let p=c.playing.as_ref()?;
        p.options.vote().map(|key|(key,p.voters.as_deref()))
    }
    /// What scripts and tools see of the sequence that plays.
    pub fn sequence_view(&self,stage:&Stage,tick:u32)->Option<Value>{
        let p=self.cutscene.as_ref()?.playing.as_ref()?;
        let s=stage.sequences.get(&p.name)?;
        let frame=s.frame(tick.saturating_sub(p.began),p.options.speed).min(s.end());
        let mut view=json!({"name":p.name,"shot":s.sequence.shots[s.shot(frame)].id,"frame":frame,"frames":s.sequence.end_frame(),
            "seconds":s.sequence.seconds_from_frame(frame),"duration":s.sequence.duration_seconds(),"speed":p.options.speed,
            "canSkip":p.options.skip.allowed(),"holdsInput":p.options.hold_input});
        if p.options.vote().is_some(){
            let of=p.voters().len();
            view["skipVotes"]=json!({"seats":p.votes,"of":of,"needed":p.options.skip_by.needed(of)});
        }
        Some(view)
    }
}
#[cfg(test)]
mod tests;
