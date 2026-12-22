//! Fixed-step simulation. Positions and decisions use integer arithmetic on every target.
//! All actions for a tick are validated before the single authoritative write phase.
use crate::*;
#[path = "passive.rs"]
mod passive;
use serde::{Serialize,Deserialize};
use serde_json::{json,Value};
use std::collections::{BTreeSet,VecDeque};

pub const PLAYER_NONE:u8 = 255;
pub const DIR:i32=1000;
const SIM_GROUP_PARALLEL_THRESHOLD: usize = if cfg!(debug_assertions) { 4 } else { 8 };
const SIM_PATH_PARALLEL_THRESHOLD: usize = if cfg!(debug_assertions) { 2 } else { 4 };
const SIM_PAIR_PARALLEL_THRESHOLD: usize = if cfg!(debug_assertions) { 4 } else { 8 };
pub fn mix(mut x:u32)->u32{x^=x>>16;x=x.wrapping_mul(0x7feb352d);x^=x>>15;x=x.wrapping_mul(0x846ca68b);x^(x>>16)}

#[derive(Clone,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum Action{#[default] Hold,Move,Engage,Advance,Rally,Regroup,TakeSeat,Walk,Use,Choose,Cancel,Dash,Input}
impl Action {pub fn name(&self)->&'static str{match self{Self::Hold=>"hold",Self::Move=>"move",Self::Engage=>"engage",Self::Advance=>"advance",Self::Rally=>"rally",Self::Regroup=>"regroup",Self::TakeSeat=>"take_seat",Self::Walk=>"walk",Self::Use=>"use",Self::Choose=>"choose",Self::Cancel=>"cancel",Self::Dash=>"dash",Self::Input=>"input"}}}

#[derive(Clone,Debug,Default,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="camelCase",default,deny_unknown_fields)]
pub struct Command{
 pub action:Action,pub seat:u8,pub groups:Vec<usize>,
 /// Only a server-issued TakeSeat may set multiple human controllers.
 /// Omitting the list preserves single-player commands and recording hashes.
 #[serde(skip_serializing_if="Vec::is_empty")]pub controlled_seats:Vec<u8>,
 #[serde(skip_serializing_if="Value::is_null")]pub input:Value,
 pub target:Option<usize>,pub point:Option<Pos>,pub facing:Option<Pos>,
 #[serde(skip_serializing_if="Option::is_none")] pub entity:Option<String>,
 pub id:String,pub tick:u32,pub append:bool,
}
impl Command {
 fn valid_control(&self,sides:usize)->bool{
    self.action==Action::TakeSeat&&(self.seat==PLAYER_NONE||(self.seat as usize)<sides)
        &&(self.controlled_seats.is_empty()||
           (self.controlled_seats.first()==Some(&self.seat)&&
            self.controlled_seats.windows(2).all(|pair|pair[0]<pair[1])&&
            self.controlled_seats.iter().all(|s|(*s as usize)<sides)))
 }
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq,Default)]
#[serde(rename_all="camelCase")]
pub struct Goal{pub action:Action,pub target:Option<usize>,pub point:Option<Pos>,pub facing:Option<Pos>}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
pub struct FormationState{
 pub id:String,pub name:String,pub owner:u8,pub role:Role,
 pub stats:FigureStats,pub shaken_below:i32,pub first:usize,pub count:usize,pub columns:i32,pub spacing:i32,
 pub anchor:Pos,pub origin:Pos,pub dir:Pos,pub center:Pos,
 pub goal:Goal,pub queue:VecDeque<Goal>,pub path:VecDeque<Pos>,pub last_goal:Option<Pos>,
 pub focus:Option<usize>,pub in_contact:bool,
 pub morale:i32,pub active:i32,pub cooldown:u32,pub rallied_until:u32,
 pub last_order:u32,pub last_progress:u32,pub routing:bool,pub compressed:i32,
 pub engaged_ticks:u32,pub reason:String,
 #[serde(default,skip_serializing_if="Option::is_none")]pub blocked:Option<Blocked>,
 #[serde(default,skip_serializing_if="Option::is_none")]pub abandoned:Option<(Pos,Pos,u32)>,
 #[serde(skip_serializing_if="std::collections::BTreeMap::is_empty")] pub components:std::collections::BTreeMap<String,Value>,
}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="camelCase")]
pub struct Blocked{pub since:u32,pub retry_at:u32,pub attempts:u32,pub reason:String}
impl FormationState{
 pub fn blocked_ticks(&self,tick:u32)->u32{
    self.blocked.as_ref().map_or(0,|b|tick.saturating_sub(b.since)+1)
 }
 fn block(&mut self,tick:u32,idx:usize,reason:&str,events:&mut Vec<Event>){
    self.path.clear();
    let b=self.blocked.get_or_insert_with(||Blocked{since:tick,retry_at:tick,attempts:0,reason:reason.into()});
    b.attempts+=1;b.retry_at=tick+(12<<((b.attempts-1).min(3))).min(60);
    if b.attempts==1||b.reason!=reason{
       events.push(Event::new(tick,"formation.blocked",Some(idx),None,None,reason))
    }
    b.reason=reason.into();
 }
 fn resumed(&mut self,tick:u32,idx:usize,events:&mut Vec<Event>){
    if self.blocked.take().is_some(){events.push(Event::new(tick,"formation.unblocked",Some(idx),None,None,"path"))}
 }
 pub fn end(&self)->usize{self.first+self.count}
 pub fn indices(&self)->std::ops::Range<usize>{self.first..self.end()}
 pub fn range(&self)->i32{if self.role==Role::Siege&&!self.ready_crew(){130}else{self.stats.interaction_radius}}
 pub fn speed(&self)->i32{self.stats.pace}
 pub fn slot(&self,rank:usize)->Pos {
    let i=rank as i32;
    let rows=(self.active.max(1)+self.columns-1)/self.columns;
    let col=2*(i%self.columns)+1-self.columns.min((self.active.max(1)-(i/self.columns)*self.columns).max(1));
    let row=2*(i/self.columns)+1-rows;
    let gap=self.spacing;
    self.anchor+self.dir.right().scale(col*gap*(100-self.compressed),200*DIR)
        -self.dir.scale(row*(gap+if self.role==Role::Cavalry{90}else{0}),2*DIR)
 }
 pub fn ready(&self)->bool{self.active>0&&!self.routing}
 pub fn state(&self)->&'static str{if self.active==0{"out"}else if self.routing{"routing"}else if self.morale<self.shaken_below{"shaken"}else{"steady"}}
}

#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
pub struct Soldier{
 pub group:usize,pub p:Pos,pub prev:Pos,pub dir:Pos,pub health:i32,pub walked:u32,
 #[serde(default,skip_serializing_if="Option::is_none")]pub detour:Option<Pos>,
 pub last_hit:u32,pub out_at:u32,pub gesture:u32,pub focus:Option<usize>
}
impl Soldier{ pub fn alive(&self)->bool{self.health>0} }
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
pub struct MatchEnd {pub winner:Option<u8>,pub reason:String,pub tick:u32,pub active:Vec<usize>}
#[derive(Debug,Clone,Serialize,Deserialize)]
#[serde(rename_all="camelCase")]
pub struct Event {
 pub tick:u32,pub kind:String,
 #[serde(skip_serializing_if="Option::is_none")] pub group:Option<usize>,
 #[serde(skip_serializing_if="Option::is_none")] pub subject:Option<usize>,
 #[serde(skip_serializing_if="Option::is_none")] pub other:Option<usize>,
 #[serde(skip_serializing_if="String::is_empty")] pub detail:String,
 #[serde(default,skip_serializing_if="Option::is_none")]pub change:Option<MoraleChange>,
}
#[derive(Debug,Clone,Serialize,Deserialize)]
pub struct MoraleChange {pub before:i32,pub after:i32,pub losses:i32,pub pressure:i32}
impl Event{
 fn morale(tick:u32,id:usize,before:i32,after:i32,losses:i32,pressure:i32,cause:&str)->Self{
     let mut event=Self::new(tick,"formation.morale",Some(id),None,None,cause);
     event.change=Some(MoraleChange{before,after,losses,pressure});
     event
 }
 pub(crate) fn new(tick:u32,kind:&str,group:Option<usize>,subject:Option<usize>,other:Option<usize>,detail:&str)->Self {
    Self{tick,kind:kind.into(),group,subject,other,detail:detail.into(),change:None}
 }
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
pub struct State{
 pub tick:u32,pub limit:u32,pub seed:u32,pub player:u8,pub sides:usize,
 #[serde(default,rename="controlledSeats",skip_serializing_if="Vec::is_empty")]pub controlled_seats:Vec<u8>,
 pub groups:Vec<FormationState>,pub units:Vec<Soldier>,
 pub result:Option<MatchEnd>,
 #[serde(default,skip_serializing_if="Option::is_none")]pub play:Option<Arcade>,
 #[serde(default,skip_serializing_if="Option::is_none")]pub passive:Option<Arcade>,
 #[serde(default,skip_serializing_if="Option::is_none")]pub walker:Option<Walker>,
 pub battle:BattleSettings,pub encounters:u16,pub sensors:BTreeSet<(usize,usize)>,
 pub eliminated:u8,pub orders:u32,
}
#[derive(Default)]
pub struct Scratch{
 pub(crate) profile:crate::sdk::Profiler,
 pub(crate) trace:Option<TurnTrace>,pub(crate) clock:Option<fn()->f64>,pub(crate) elapsed:[f64;7],
 crowd:crate::crowd::Crowd,hits:Vec<i32>,pairs:Vec<(usize,usize)>,
 contacts:Vec<i32>,targets:Vec<Option<usize>>
}

impl Scratch{
   #[inline] pub(crate) fn measure(&mut self,slot:usize){
      if let Some(now)=self.clock{self.elapsed[slot]=now()}
   }
}
impl State{
 pub fn start(p:&Project,nav:&Navigation,seed:u32,player:u8)->Result<Self>{
    let mut groups=vec![];let mut units=vec![];
    let sides=p.game.armies.len();let battle=p.battle_settings()?;
    let play=p.game.play.as_ref().map(|c|Arcade::start_with_seed(p,nav.stage.as_deref().ok_or("missing game stage")?,c,seed)).transpose()?;
    let walker=if sides==0&&play.is_none(){
        if player!=PLAYER_NONE&&player!=0{return Err("the journey has one seat".into())}
        Some(nav.level.as_ref().ok_or("Add Player, Walkable and Goal or deploy two to four armies.")?.start(nav)?)
    }else{None};
    if play.is_some()&&player!=PLAYER_NONE&&player!=0{return Err("unknown seat".into())}
    let player=if walker.is_some()||play.is_some(){0}else{player};
    if player!=PLAYER_NONE&&player as usize>=sides.max(1){return Err("invalid seat".into())}
    for e in &p.scene.entities {
        let Some(f)=&e.components.formation else{continue};
        let owner=p.side(&f.owner).ok_or("owner")? as u8;
        let [x,_,z]=e.components.transform.translation;
        let rotation=if sides==4{((seed.wrapping_sub(p.game.seed))&3) as i32}else{0};
        let pos=Pos::metres(x,z).lane(rotation);
        if !nav.valid(pos,f.kind.radius()){return Err(format!("formation.blocked: {} at {:?}",e.id,pos))}
        let g=FormationState{
        id:e.id.clone(),name:e.name.clone(),owner,role:f.kind,
        stats:battle.stats(f.kind),shaken_below:battle.shaken_below,first:units.len(),count:f.count as usize,columns:f.columns as i32,spacing:(f.spacing_m*100.).round()as i32,
        anchor:pos,origin:pos,dir:Pos(f.facing[0],f.facing[1]).norm(DIR).lane(rotation),center:pos,
        goal:Goal::default(),queue:VecDeque::new(),path:VecDeque::new(),last_goal:None,
        focus:None,in_contact:false,morale:100,active:f.count as i32,cooldown:0,rallied_until:0,
        last_order:0,last_progress:0,routing:false,compressed:0,components:e.components.custom.clone(),engaged_ticks:0,blocked:None,abandoned:None,reason:"deployed".into()};
        for n in 0..g.count {
            let p=nav.separate(g.slot(n),if f.kind==Role::Siege{38}else{f.kind.radius()});
            if !nav.valid(p,36){return Err(format!("formation.slot_blocked: {} member {n}",e.id))}
            units.push(Soldier{group:groups.len(),p,prev:p,dir:g.dir,detour:None,health:100,walked:0,last_hit:0,out_at:0,gesture:0,focus:None})
        }
        groups.push(g)
    }
    let mut initial=Self{walker,play,passive:None,battle,tick:0,limit:p.game.tick_limit,seed,player,sides,controlled_seats:vec![],groups,units,result:None,encounters:0,sensors:BTreeSet::new(),eliminated:0,orders:0};
    if let Some(config)=&p.game.passive{
        let stage=nav.stage.as_deref().ok_or("missing passive extension stage")?;
        let mut host=Arcade::start_with_seed(p,stage,config,seed)?;
        host.capture_subjects(stage,&initial)?;
        host.previous.clone_from(&host.poses);
        initial.passive=Some(host);
    }
    Ok(initial)
 }
 pub fn active(&self)->Vec<usize>{
    if self.play.is_some()||self.walker.is_some(){return vec![1]}
    let mut v=vec![0;self.sides];
    for g in &self.groups{if g.ready(){v[g.owner as usize]+=g.active as usize}}
    v
 }
 pub fn digest(&self)->String{fingerprint(self)}
 pub fn counts(&self)->Vec<Value>{
    (0..self.sides).map(|owner|{
      let mut states=[0;4];let mut roles=[0;3];let mut alive=[0;3];
      for g in self.groups.iter().filter(|x|x.owner as usize==owner){
       let active=g.active as usize;
       states[if g.routing{2}else if g.morale<g.shaken_below{1}else{0}]+=active;
       states[3]+=g.count-active;
       roles[g.role as usize]+=g.count;alive[g.role as usize]+=active;
      }
      json!({"seat":owner,"steady":states[0],"shaken":states[1],"routing":states[2],"out":states[3],
          "active":states[0]+states[1],"foot":roles[0],"riders":roles[1],"crew":roles[2],
          "presentByRole":alive,"total":states.iter().sum::<usize>()})
    }).collect()
 }
 pub fn invariant(&self)->Result<()>{
    if self.play.is_some() && self.passive.is_some(){return Err("conflicting simulation hosts".into())}
    if let Some(game)=self.host(){
        game.camera.validate()?;
        for rt in game.render_targets.values(){rt.validate()?;}
        game.physics.validate()?;
        game.decals.validate()?;
        game.bends.validate()?;
        game.validate_gpu_params()?;
    }
    if let Some(w)=&self.walker{if self.sides!=0||!w.p.inside()||!w.prev.inside()||!self.units.is_empty(){return Err("invalid player state".into())}}
    let mut first=0;
    for (id,g) in self.groups.iter().enumerate(){
        if g.first!=first||g.end()>self.units.len()||g.owner as usize>=self.sides||!g.anchor.inside(){return Err(format!("invalid formation {id}"))}
        let mut active=0;
        for i in g.indices(){let s=&self.units[i];if s.group!=id||!s.p.inside()||s.health<0||s.health>100||s.alive()!=(s.out_at==0){return Err(format!("invalid member {i}"))}active+=s.alive() as i32;}
        if active!=g.active||!(0..=100).contains(&g.morale){return Err(format!("roster mismatch {id}"))}
        first=g.end()
    }
    if first!=self.units.len(){return Err("unassigned member".into())}
    Ok(())
 }
 pub fn summary(&self)->Value{
    if let Some(game)=&self.play{return json!({"tick":self.tick,"seed":self.seed,"seat":0,"limit":self.limit,"outcome":self.result,"orders":self.orders,
         "play":{"actors":game.poses.len(),"bodies":game.physics.len(),"state":game.state,"camera":game.camera,"ui":game.ui}})}
    let mut summary=if let Some(w)=&self.walker{
        json!({"tick":self.tick,"limit":self.limit,"seed":self.seed,"seat":0,"walker":w,"outcome":self.result,"orders":self.orders})
    }else{
        json!({"tick":self.tick,"limit":self.limit,"seed":self.seed,"seat":self.player,"armies":self.counts(),"outcome":self.result,
         "pairs":self.encounters.count_ones(),"formations":self.groups.len(),"members":self.units.len(),"orders":self.orders})
    };
    if let Some(host)=&self.passive{
        summary["extensionHost"]=json!({"mode":"passive","actors":host.poses.len(),"bodies":host.physics.len()})
    }
    summary
 }
 fn nearest(&self,i:usize,bias:bool)->Option<usize>{
    let g=&self.groups[i];
    self.groups.iter().enumerate().filter(|(_,j)|j.owner!=g.owner&&j.ready())
    .min_by_key(|(k,_)|self.rank_target(i,*k,bias)).map(|(k,_)|k)
 }
 fn auto(&self,seat:u8,controllers:&[u8],next:u32)->Vec<Command>{
    let mut out=vec![];
    if next%self.battle.planner_interval!=0{return out}
    for (i,g) in self.groups.iter().enumerate(){
        if g.owner==seat||controllers.contains(&g.owner)||g.active==0{continue}
        let mut target=None;
        let action=if g.cooldown==0&&g.morale<self.battle.auto_rally_below{Action::Rally}
        else if g.routing{continue}
        else if g.last_order==0&&next<=6*self.battle.planner_interval{Action::Advance}
        else{
            if g.last_order>0&&next-g.last_order<self.battle.renew_after&&g.goal.action!=Action::Hold{continue}
            let Some(k)=self.nearest(i,true)else{continue};
            if g.goal.target==Some(k)&&g.goal.action==Action::Engage&&next-g.last_order<self.battle.stick_with_goal{continue}
            target=Some(k);Action::Engage
        };
        out.push(Command{action,seat:g.owner,target,tick:next,id:format!("ai-{next}-{i}"),groups:vec![i],..Default::default()})
    }
    out
 }
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
pub struct Receipt{pub tick:u32,pub id:String,pub groups:Vec<usize>,pub accepted:bool,pub reason:String,#[serde(rename="perGroup")]pub per_group:Vec<String>}
struct BatchPlan{
 cmd:Command, verdict_span:std::ops::Range<usize>, cause:String,
 goals:Vec<(Goal,Vec<Pos>)>, ai:bool, reasons:Vec<String>
}
#[derive(Default)]
pub struct Step {pub events:Vec<Event>,pub receipts:Vec<Receipt>}
fn complete_goal(g:&mut FormationState){
    g.goal=g.queue.pop_front().unwrap_or_default();g.blocked=None;g.path.clear();g.last_goal=None;g.focus=None;
}

impl State {
 fn plans(&self,commands:&[Command],nav:&Navigation,rules:&mut impl OrderPolicy,meter:&mut Scratch)->Result<Vec<BatchPlan>>{
    let mut seat=self.player;
    let tick=self.tick+1;
    let mut plans=Vec::<BatchPlan>::new();
    let mut requests=Vec::<Intent>::new();
    let mut writes=BTreeSet::new();
    let mut controllers=self.controlled_seats.as_slice();
    let requested=commands.iter().rev().find(|c|c.valid_control(self.sides));
    let ai=self.auto(requested.map_or(seat,|c|c.seat),
        requested.map_or(controllers,|c|c.controlled_seats.as_slice()),tick);
    for (cmd,auto) in commands.iter().map(|o|(o,false)).chain(ai.iter().map(|o|(o,true))){
        let start=requests.len();
        let mut reason="";
        let mut reasons=vec![];let mut goals=vec![];
        if cmd.action==Action::TakeSeat{
           if cmd.valid_control(self.sides){seat=cmd.seat;controllers=&cmd.controlled_seats}else{reason="unknown_seat"}
        }else if !cmd.controlled_seats.is_empty(){reason="invalid_controller_list"
        }else if matches!(cmd.action,Action::Walk|Action::Use|Action::Choose|Action::Dash|Action::Cancel){reason="unknown_action"}
        else if !auto&&(seat==PLAYER_NONE||(seat!=cmd.seat&&!controllers.contains(&cmd.seat))){reason="no_control"}
        else if cmd.groups.is_empty()||cmd.groups.len()>MAX_GROUPS||cmd.groups.iter().any(|&i|i>=self.groups.len()){reason="unknown_group"}
        else if cmd.facing.is_some_and(|d|!d.inside()||d==Pos::ZERO){reason="invalid_facing"}
        else if cmd.point.is_some_and(|p|!p.inside()){reason="outside_map"}
        else{
            let mut ids=BTreeSet::new();
            let centroid=cmd.groups.iter().fold(Pos::ZERO,|a,&i|a+self.groups[i].center).scale(1,cmd.groups.len() as i32);
            // Precompute Move/Regroup A* paths in parallel when a multi-group order
            // issues enough path queries, preserving exact canonical group order.
            let precomputed_paths:Option<Vec<Option<Vec<Pos>>>>=if matches!(cmd.action,Action::Move|Action::Regroup)
                && cmd.groups.len()>=SIM_PATH_PARALLEL_THRESHOLD
                && crate::parallel::configured_threads()>1
            {
                Some(crate::parallel::par_map_indexed(&cmd.groups,SIM_PATH_PARALLEL_THRESHOLD,|_,&idx|{
                    let g=&self.groups[idx];
                    let p=if cmd.action==Action::Regroup{Some(g.origin)}else{cmd.point}?;
                    let p=if cmd.action==Action::Move&&cmd.groups.len()>1{(p+(g.center-centroid).scale(3,5)).clamp()}else{p};
                    nav.path(g.anchor,p,g.role.radius())
                }))
            }else{None};
            for (group_pos,&idx) in cmd.groups.iter().enumerate(){
                let g=&self.groups[idx];
                let valid_owner=g.owner==cmd.seat;
                let mut goal=Goal{action:cmd.action.clone(),point:None,target:None,facing:cmd.facing.map(|v|v.norm(DIR))};
                let mut path=vec![];let mut ok=true;
                match cmd.action{
                   Action::Move|Action::Regroup=>{
                      if let Some(p)=if cmd.action==Action::Regroup{Some(g.origin)}else{cmd.point}{
                          let p=if cmd.action==Action::Move&&cmd.groups.len()>1{(p+(g.center-centroid).scale(3,5)).clamp()}else{p};
                          goal.point=Some(p);
                          let trail=if let Some(cache)=&precomputed_paths{
                              cache[group_pos].clone()
                          }else{
                              nav.path(g.anchor,p,g.role.radius())
                          };
                          if let Some(trail)=trail{path=trail}else{ok=false}
                      }else{ok=false}
                   }
                   Action::Engage=>{ok=cmd.target.is_some_and(|i|self.groups.get(i).is_some_and(|x|x.owner!=g.owner&&x.ready()));goal.target=cmd.target}
                   _=>{}
                }
                let active=g.active>0&&(!g.routing||cmd.action==Action::Rally);
                let failure=if !valid_owner{"foreign"}else if !active{"inactive"}else if !ok{"invalid_goal"}
                 else if !ids.insert(idx){"duplicate"}
                 else if g.cooldown>0&&cmd.action==Action::Rally{"cooldown"}else if cmd.append&&g.queue.len()>=8{"queue_full"}else{""};
                if reason.is_empty(){reason=failure}
                reasons.push(failure.to_string());
                requests.push(Intent{id:requests.len(),tick,seat:cmd.seat,owner:g.owner,active,valid_goal:ok,action:cmd.action.name(),formation:&g.id,cooldown:g.cooldown,queue_size:g.queue.len(),append:cmd.append,morale:g.morale as u8,components:&g.components});
                goals.push((goal,path));
            }

        }
        plans.push(BatchPlan{cmd:cmd.clone(),verdict_span:start..requests.len(),cause:reason.into(),goals,ai:auto,reasons});
    }
    // Time active VM batches only. A planner tick with no candidates performs no host work.
    let replies=if requests.is_empty(){Vec::new()}else{
        meter.measure(1);
        let replies=rules.decide(&requests)?;
        meter.measure(2);
        replies
    };
    for plan in &mut plans{
        for ((cause,idx),answer) in plan.reasons.iter_mut().zip(&plan.cmd.groups).zip(&replies[plan.verdict_span.clone()]){
            if cause.is_empty() {
                if answer.result!="accept"{*cause=answer.result.clone()}
                else if writes.contains(idx){*cause="busy".into()}
            }
            if plan.cause.is_empty()&&!cause.is_empty(){plan.cause=cause.clone()}
        }
        if plan.cause.is_empty()&&plan.cmd.action!=Action::TakeSeat{writes.extend(plan.cmd.groups.iter().copied());}
        for cause in &mut plan.reasons{
            if cause.is_empty(){*cause=if plan.cause.is_empty(){"accept"}else{"group_rejected"}.into()}
        }
    }
    Ok(plans)
 }
 fn apply(&mut self,plan:BatchPlan,step:&mut Step){
    let tick=self.tick;
    let cmd=plan.cmd;
    let accepted=plan.cause.is_empty();
    if accepted{
      self.orders+=1;
      if cmd.action==Action::TakeSeat{
        self.player=cmd.seat;
        self.controlled_seats.clone_from(&cmd.controlled_seats);
        step.events.push(Event::new(tick,"control.changed",None,None,None,&cmd.seat.to_string()))
      }
      for (&idx,(goal,path)) in cmd.groups.iter().zip(plan.goals){
         let g=&mut self.groups[idx];
         g.last_order=tick;
         g.reason=if plan.ai{format!("ai.{}",goal.action.name())}else{format!("input.{}",goal.action.name())};
         if goal.action==Action::Rally{
           let (before,prev)=(g.morale,g.state());
           g.cooldown=self.battle.rally_cooldown;g.morale=(g.morale+self.battle.rally_points).min(100);g.rallied_until=tick+self.battle.rally_duration;
           if g.routing {g.routing=false;g.goal=Goal::default();g.path.clear();g.anchor=g.center;g.blocked=None;g.last_goal=None}
           if before!=g.morale{step.events.push(Event::morale(tick,idx,before,g.morale,0,0,"rally"))}
           if prev!=g.state(){step.events.push(Event::new(tick,"formation.state",Some(idx),None,None,g.state()))}
           step.events.push(Event::new(tick,"formation.rallied",Some(idx),None,None,&g.reason))
         }else if cmd.append&&g.goal.action!=Action::Hold{
           g.queue.push_back(goal)
         }else{
           g.queue.clear();g.focus=goal.target;g.last_goal=goal.point;g.blocked=None;
           if goal.action==Action::Hold{g.anchor=g.center}
           g.path=path.into();g.goal=goal;g.last_progress=tick;
         }
         step.events.push(Event::new(tick,"order.accepted",Some(idx),None,cmd.target,&g.reason))
      }
    }else{step.events.push(Event::new(tick,"order.rejected",cmd.groups.first().copied(),None,cmd.target,&plan.cause))}
    if !plan.ai{step.receipts.push(Receipt{tick,id:cmd.id,groups:cmd.groups,accepted,per_group:plan.reasons,reason:if accepted{"accept".into()}else{plan.cause}})}
 }

 /// All fallible script calls and input planning precede the commit barrier.
 pub fn step(&mut self,commands:&[Command],nav:&Navigation,rules:&mut impl OrderPolicy,temp:&mut Scratch)->Result<Step>{
    self.do_step(commands,nav,rules,temp,false)
 }
 /// Only for a private copy owned by a level transaction. On any error
 /// the caller must discard it. Public step keeps its original write set.
 pub(crate) fn step_staged(&mut self,commands:&[Command],nav:&Navigation,rules:&mut impl OrderPolicy,temp:&mut Scratch)->Result<Step>{
    self.do_step(commands,nav,rules,temp,true)
 }
 fn do_step(&mut self,commands:&[Command],nav:&Navigation,rules:&mut impl OrderPolicy,temp:&mut Scratch,staged:bool)->Result<Step>{
    if self.result.is_some(){return Err("match_finished".into())}
    if let Some(trace)=temp.trace.as_mut(){trace.orders.clear();trace.contributions.clear();}
    temp.elapsed=[0.;7];
    temp.measure(0);
    if let Some(play)=if staged{self.play.take()}else{self.play.clone()}{
        return self.script_tick(play,commands,nav,rules,temp)
    }
    if self.passive.is_some(){return self.passive_tick(commands,nav,rules,temp)}
    self.controller_tick(commands,nav,rules,temp)
 }
 fn controller_tick(&mut self,commands:&[Command],nav:&Navigation,rules:&mut impl OrderPolicy,temp:&mut Scratch)->Result<Step>{
    if self.walker.is_some(){return self.walk_turn(commands,nav,rules,temp)}
    let plans=if !commands.is_empty()||(self.tick+1)%self.battle.planner_interval==0{self.plans(commands,nav,rules,temp)?}else{vec![]};
    self.tick+=1;
    let mut step=Step::default();
    for plan in plans{
        if let Some(trace)=temp.trace.as_mut(){
            trace.orders.push(OrderTrace{command:plan.cmd.clone(),ai:plan.ai,accepted:plan.cause.is_empty(),
                reason:if plan.cause.is_empty(){"accept".into()}else{plan.cause.clone()},per_group:plan.reasons.clone()});
        }
        self.apply(plan,&mut step)
    }
    temp.measure(3);
    self.steer(nav,temp,&mut step.events);
    temp.measure(4);
    temp.crowd.advance(self,nav);
    temp.measure(5);
    self.resolve(temp,&mut step.events);
    self.commit(nav,&mut step.events);
    Ok(step)
 }

 fn steer(&mut self,nav:&Navigation,s:&mut Scratch,events:&mut Vec<Event>){
    let tick=self.tick;
    s.targets.clear();
    let pick_target=|id:usize,g:&FormationState|->Option<usize>{
        if g.ready(){
            let pinned=g.goal.target.filter(|&i|self.groups[i].ready());
            pinned.or_else(||{
              if g.goal.action==Action::Advance||g.goal.action==Action::Engage{self.nearest(id,true)}
              else if g.goal.action==Action::Hold{self.nearest(id,false).filter(|&k|self.groups[k].center.dist(g.center)<g.range()+245)}
              else{None}
            })
        }else{None}
    };
    if self.groups.len()>=SIM_GROUP_PARALLEL_THRESHOLD && crate::parallel::configured_threads()>1 {
        let computed=crate::parallel::par_map_indexed(&self.groups,SIM_GROUP_PARALLEL_THRESHOLD,pick_target);
        s.targets.extend(computed);
    }else{
        for (id,g) in self.groups.iter().enumerate(){
            s.targets.push(pick_target(id,g));
        }
    }
    let steer_one=|idx:usize,g:&mut FormationState,target:Option<usize>,focus:Option<Pos>,out_events:&mut Vec<Event>|{
        if g.active==0{return}
        g.cooldown=g.cooldown.saturating_sub(1);
        let mut point=g.goal.point;
        g.focus=target;
        if g.routing{
           let edge=g.origin.norm(6800).clamp();
           point=Some(nav.separate(edge,g.role.radius()));
        }else if g.goal.action==Action::Engage&&target!=g.goal.target{
            if !g.queue.is_empty(){complete_goal(g);return}
            g.goal.target=target;
        }
        if let Some(q)=focus{
            if matches!(g.goal.action,Action::Advance|Action::Engage){
               let distance=g.anchor.dist(q);
               let stop=if g.ready_crew(){720}else{130};
               let dest=if distance>stop{q+(g.anchor-q).norm(stop)}else{g.anchor};
               point=Some(nav.separate(dest,g.role.radius()))
            }
        }
        if let Some(goal)=point{
            let changed=g.last_goal.is_none_or(|old|old.dist(goal)>100||g.path.is_empty()&&old.dist(goal)>20);
            // A stationary target still needs a retry. Back off for a blocked
            // moving target too, to bound worst-case pathfinding work.
            let retry=g.blocked.as_ref().map_or(changed,|b|tick>=b.retry_at);
            if retry{
                g.last_goal=Some(goal);
                if let Some(path)=nav.path(g.anchor,goal,g.role.radius()){
                    g.resumed(tick,idx,out_events);
                    g.path=path.into()
                }else{
                    g.block(tick,idx,"no_path",out_events);
                }
            }
        }else{g.blocked=None;}
        let dest=g.path.front().copied();
        let mut facing=dest.map(|dst|dst-g.anchor).filter(|v|v.len()>8).or_else(||focus.map(|p|p-g.center)).unwrap_or(g.dir);
        if let Some(dst)=dest {
            let speed=g.speed()+if g.routing{2}else{0};
            let old=g.anchor;
            g.anchor=g.anchor.toward(dst,speed);
            if old!=g.anchor{g.last_progress=tick}
            if g.anchor==dst{
                g.path.pop_front();
                if g.path.is_empty()&&!g.routing&&matches!(g.goal.action,Action::Move|Action::Regroup) {
                   if let Some(d)=g.goal.facing{g.dir=d;facing=d}
                   complete_goal(g);
                   out_events.push(Event::new(tick,"formation.arrived",Some(idx),None,None,"destination"))
                }
            }else if tick>g.last_progress+180{
                g.block(tick,idx,"stalled",out_events);g.last_goal=None
            }
        }else if let Some(d)=g.goal.facing{facing=d}
        if facing.len2()>0{
           let goal=facing.norm(DIR);
           let perp=g.dir.right();
           let turn=if goal.dot(g.dir) < -800_000{perp}else{goal};
           g.dir=g.dir.toward(turn,70).norm(DIR)
        }
        if tick%8==0{
            let margin=g.columns*g.spacing/2+60;
            let limit=if nav.valid(g.anchor,margin){0}else{42};
            g.compressed+=(limit-g.compressed).clamp(-7,7);
        }
    };
    if self.groups.len()>=SIM_GROUP_PARALLEL_THRESHOLD && crate::parallel::configured_threads()>1 {
        // `g.center` is never mutated during `steer`, so snapshotting focus
        // centers makes every formation completely independent.
        let focus_centers:Vec<Option<Pos>>=s.targets.iter().map(|t|t.map(|k|self.groups[k].center)).collect();
        let targets=&s.targets;
        let mut per_group_events:Vec<Vec<Event>>=(0..self.groups.len()).map(|_|Vec::new()).collect();
        let mut work:Vec<(&mut FormationState,&mut Vec<Event>)>=self.groups.iter_mut().zip(per_group_events.iter_mut()).collect();
        crate::parallel::par_for_each_mut_chunks(&mut work,SIM_GROUP_PARALLEL_THRESHOLD,1,|start,chunk|{
            for (offset,(g,ev)) in chunk.iter_mut().enumerate(){
                let idx=start+offset;
                steer_one(idx,g,targets[idx],focus_centers[idx],ev);
            }
        });
        for mut ev in per_group_events{
            events.append(&mut ev);
        }
    }else{
        for idx in 0..self.groups.len(){
            let target=s.targets[idx];
            let focus=target.map(|k|self.groups[k].center);
            let g=&mut self.groups[idx];
            steer_one(idx,g,target,focus,events);
        }
    }
 }
 fn resolve(&mut self,s:&mut Scratch,events:&mut Vec<Event>){
    // Contact is a symmetric board-game contest. Both groups contribute from the same snapshot.
    let tick=self.tick;
    if tick%self.battle.contest_interval!=0{return}
    s.contacts.clear();s.contacts.resize(self.groups.len(),0);
    s.hits.clear();s.hits.resize(self.units.len(),0);s.pairs.clear();
    for (i,a) in self.groups.iter().enumerate(){
      if !a.ready(){continue}
      for (j,b) in self.groups.iter().enumerate().skip(i+1){
         if a.owner==b.owner||!b.ready(){continue}
         if a.center.dist(b.center)>a.range().max(b.range())&&!s.crowd.touching(i,j){continue}
         s.pairs.push((i,j));
         let bit=1<<(a.owner.min(b.owner)*4+a.owner.max(b.owner));
         if self.encounters&bit==0{
            self.encounters|=bit;
            events.push(Event::new(tick,"contest.started",Some(i),None,Some(j),"first_contact"))
         }
         s.contacts[i]+=1;s.contacts[j]+=1;
      }
    }
    let mut loss=vec![0;self.groups.len()];
    if s.pairs.len()>=SIM_PAIR_PARALLEL_THRESHOLD && crate::parallel::configured_threads()>1 {
        let capture_trace=s.trace.is_some();
        let contacts=&s.contacts;
        let groups=&self.groups;
        let units=&self.units;
        let seed=self.seed;
        let battle=&self.battle;
        let pair_outputs=crate::parallel::par_map_indexed(&s.pairs,SIM_PAIR_PARALLEL_THRESHOLD,|_,&(a,b)|{
            let mut hit_deltas:Vec<(usize,i32)>=Vec::new();
            let mut gestures:Vec<usize>=Vec::new();
            let mut contribs:Vec<Contribution>=Vec::new();
            for (i,j) in [(a,b),(b,a)]{
                let g=&groups[i];let other=&groups[j];
                let salt=mix(seed.wrapping_mul(66437)^tick.wrapping_mul(1664525)^(i as u32*9173)^(j as u32*75721));
                let pool=if g.role==Role::Siege&&!g.ready_crew(){battle.foot.rating}else{g.stats.rating};
                let scaled=pool*g.active*(g.morale+100)*(if tick<g.rallied_until{battle.rally_factor_tenths}else{10});
                let divisor=200*10*contacts[i]*battle.point_cost;
                let points=(scaled+(salt%divisor as u32)as i32)/divisor;
                let mut members=[0;64];let mut n=0;
                for u in other.indices(){if units[u].alive(){members[n]=u;n+=1}}
                if n==0{continue}
                let mut shares=Vec::new();
                for k in 0..((points+4)/5){
                    let slot=mix(salt^(k as u32*31))as usize%n;
                    let share=(points-k*5).min(5);
                    hit_deltas.push((members[slot],share));
                    if capture_trace{shares.push((members[slot],share))}
                }
                if capture_trace{
                    contribs.push(Contribution{source:i,target:j,sample:salt,rating:pool,participants:g.active,
                        contacts:contacts[i],morale:g.morale,points,shares});
                }
                for u in g.indices(){
                    if units[u].alive()&&mix(salt^u as u32)%5==0{
                        gestures.push(u);
                    }
                }
            }
            (hit_deltas,gestures,contribs)
        });
        for (hit_deltas,gestures,mut contribs) in pair_outputs{
            for (u,share) in hit_deltas{s.hits[u]+=share}
            for u in gestures{self.units[u].gesture=tick}
            if let Some(trace)=s.trace.as_mut(){trace.contributions.append(&mut contribs)}
        }
    }else{
        for &(a,b) in &s.pairs {
            for (i,j) in [(a,b),(b,a)]{
              let g=&self.groups[i];let other=&self.groups[j];
              let salt=mix(self.seed.wrapping_mul(66437)^tick.wrapping_mul(1664525)^(i as u32*9173)^(j as u32*75721));
              // Seeded tokens determine how a group's shared contest points are distributed.
              let pool=if g.role==Role::Siege&&!g.ready_crew(){self.battle.foot.rating}else{g.stats.rating};
              let scaled=pool*g.active*(g.morale+100)*(if tick<g.rallied_until{self.battle.rally_factor_tenths}else{10});
              let divisor=200*10*s.contacts[i]*self.battle.point_cost;
              let points=(scaled+(salt%divisor as u32)as i32)/divisor;
              let mut members=[0;64];let mut n=0;
              for u in other.indices(){if self.units[u].alive(){members[n]=u;n+=1}}
              if n==0{continue}
              let mut shares=Vec::new();
              for k in 0..((points+4)/5){
                 let slot=mix(salt^(k as u32*31))as usize%n;
                 let share=(points-k*5).min(5);
                 s.hits[members[slot]]+=share;
                 if s.trace.is_some(){shares.push((members[slot],share))}
              }
              if let Some(trace)=s.trace.as_mut(){
                 trace.contributions.push(Contribution{source:i,target:j,sample:salt,rating:pool,participants:g.active,
                     contacts:s.contacts[i],morale:g.morale,points,shares});
              }
              for u in g.indices(){
                  if self.units[u].alive()&&mix(salt^u as u32)%5==0{
                      self.units[u].gesture=tick;
                  }
              }
            }
        }
    }
    for (id,u) in self.units.iter_mut().enumerate(){
       if s.hits[id]==0||!u.alive(){continue}
       u.last_hit=tick;u.health=(u.health-s.hits[id]).max(0);
       if u.health==0{
          u.out_at=tick;loss[u.group]+=1;
          events.push(Event::new(tick,"member.out",Some(u.group),Some(id),None,"contest"))
       }
    }
    for (id,g) in self.groups.iter_mut().enumerate(){
       if g.active==0{continue}
       let prev=g.state();
       let prev_alive=g.active;
       let before=g.morale;
       g.active-=loss[id];
       if g.role==Role::Siege&&g.active<2&&g.abandoned.is_none(){
           g.abandoned=Some((g.center,g.dir,tick));
           events.push(Event::new(tick,"crew.changed",Some(id),None,None,"incomplete"));
       }
       let enemy_count=s.contacts[id];
       g.in_contact=enemy_count>0;
       let pressure=if tick%self.battle.contact_stress_interval==0{enemy_count.min(3)}else{0};
       if g.in_contact{
         g.engaged_ticks+=self.battle.contest_interval;
         let shock=loss[id]*self.battle.loss_stress/g.count as i32+pressure;
         g.morale=(g.morale-shock).max(0);
       }else if !g.routing&&tick%self.battle.recovery_interval==0{
         g.morale=(g.morale+self.battle.recovery_points).min(100);
       }
       if before!=g.morale{
           let cause=match (loss[id]>0,pressure>0){(true,true)=>"loss_and_pressure",(true,false)=>"loss",(false,true)=>"pressure",_=>"recovery"};
           events.push(Event::morale(tick,id,before,g.morale,loss[id],pressure,cause));
       }
       if g.active==0{g.blocked=None}
       if g.morale<self.battle.route_below&&g.active>0&&!g.routing{
           g.routing=true;g.blocked=None;g.goal=Goal::default();g.queue.clear();g.path.clear();g.last_goal=None;
           g.reason="morale".into();
       }
       if g.routing&&((g.center.0.abs()>4810||g.center.1.abs()>4810)||tick>g.last_progress+600){
          for i in g.indices(){let u=&mut self.units[i];if u.alive(){
              u.health=0;u.out_at=tick;events.push(Event::new(tick,"member.out",Some(id),Some(i),None,"left_field"));
          }}
          g.active=0;g.blocked=None;g.reason="left_field".into()
       }
       if prev!=g.state(){events.push(Event::new(tick,"formation.state",Some(id),None,None,g.state()))}
       if prev_alive!=g.active{events.push(Event::new(tick,"formation.count",Some(id),None,None,&g.active.to_string()))}
    }
 }
 fn commit(&mut self,nav:&Navigation,events:&mut Vec<Event>){
    let tick=self.tick;
    if !nav.sensors.is_empty(){
       for (id,g) in self.groups.iter().enumerate(){
         for (j,zone) in nav.sensors.iter().enumerate(){
            let key=(id,j);let inside=g.ready()&&zone.contains(g.center,0);
            let event=if inside&&self.sensors.insert(key){"trigger.enter"}else if !inside&&self.sensors.remove(&key){"trigger.exit"}else{continue};
            events.push(Event::new(tick,event,Some(id),None,None,&zone.id))
         }
       }
    }
    if tick%self.battle.contest_interval!=0&&tick<self.limit{return}
    let active=self.active();
    for (side,&alive) in active.iter().enumerate(){
        if alive>0||self.eliminated&(1<<side)!=0{continue}
        self.eliminated|=1<<side;
        for (idx,g) in self.groups.iter_mut().enumerate().filter(|(_,g)|g.owner as usize==side){
            for id in g.indices(){let u=&mut self.units[id];if u.alive(){
                u.health=0;u.out_at=tick;events.push(Event::new(tick,"member.out",Some(idx),Some(id),None,"eliminated"));
            }}
            g.active=0;g.routing=false;g.blocked=None;g.in_contact=false
        }
        events.push(Event::new(tick,"army.eliminated",None,None,None,&side.to_string()))
    }
    let left=active.iter().filter(|n|**n>0).count();
    if left>1&&tick<self.limit{return}
    let most=active.iter().copied().max().unwrap_or(0);
    let winning:Vec<_>=active.iter().enumerate().filter_map(|(i,n)|if *n==most&&most>0{Some(i as u8)}else{None}).collect();
    let winner=if winning.len()==1{Some(winning[0])}else{None};
    let reason=if winner.is_none(){"draw"}else if left==1{"last_banner"}else{"time_limit"};
    self.result=Some(MatchEnd{tick,winner,reason:reason.into(),active});
    events.push(Event::new(tick,"match.ended",None,None,None,reason))
 }
}
#[cfg(test)]
mod test_state {
    use super::*;
    #[test]
    fn unreachable_path_is_retried_and_recovered() {
        let project=crate::fixtures::example();
        let mut nav=Navigation::default();
        let mut state=State::start(&project,&nav,project.game.seed,0).unwrap();
        let (mut events,mut scratch)=(vec![],Scratch::default());
        let start=state.groups[0].anchor;
        let goal=Pos::ZERO;
        state.groups[0].goal=Goal{action:Action::Move,point:Some(goal),..Default::default()};
        nav.solids.push(crate::Disc{id:"unavailable".into(),center:goal,radius:280});
        for tick in 1..=35 {
            state.tick=tick;
            state.steer(&nav,&mut scratch,&mut events);
        }
        assert_eq!(events.iter().filter(|e|e.kind=="formation.blocked").count(),1);
        let blocked=state.groups[0].blocked.as_ref().unwrap();
        assert_eq!((blocked.since,blocked.attempts,blocked.retry_at),(1,2,37));
        assert_eq!(state.groups[0].blocked_ticks(35),35);
        assert_eq!(state.groups[0].anchor,start);
        nav.solids.clear();
        state.tick=37;
        state.steer(&nav,&mut scratch,&mut events);
        assert_eq!(state.groups[0].blocked_ticks(37),0);
        assert_eq!(events.last().unwrap().kind,"formation.unblocked");
        assert!(state.groups[0].anchor.dist(goal)<start.dist(goal));
    }
}
