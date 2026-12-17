//! A second rule set built on the same tick, scripts, navigation, events and
//! recording format. There are no army, order group or battle dependencies here.
use crate::*;
use serde::{Deserialize,Serialize};
use serde_json::{json,Value};
use std::collections::{BTreeMap,BTreeSet,VecDeque};

#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
#[serde(default,deny_unknown_fields,rename_all="camelCase")]
pub struct Player{
    pub goal:String,pub color:String,pub speed:f32,pub radius:f32,
    pub dash_ticks:u32,pub recharge_ticks:u32,pub inventory:BTreeMap<String,u16>,
}
impl Default for Player{
    fn default()->Self{Self{goal:String::new(),color:"#C65D37".into(),speed:4.2,radius:0.38,
        dash_ticks:24,recharge_ticks:108,inventory:Default::default()}}
}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Walkable{pub size:[f32;2]}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
#[serde(default,deny_unknown_fields)]
pub struct Objective{pub radius:f32,pub requires:Vec<String>,pub message:String}
impl Default for Objective{
    fn default()->Self{Self{radius:1.5,requires:vec![],message:"Destination reached".into()}}
}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Default)]
#[serde(deny_unknown_fields,default)]
pub struct OptionLine{
    pub label:String,pub next:Option<String>,pub give:BTreeMap<String,u16>,pub cost:BTreeMap<String,u16>,
}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Line{pub text:String,pub choices:Vec<OptionLine>}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
#[serde(default,deny_unknown_fields,rename_all="camelCase")]
pub struct Interaction{
    pub prompt:String,pub radius:f32,pub priority:i32,pub face_target:bool,pub automatic:bool,
    pub requires:Vec<String>,pub cost:BTreeMap<String,u16>,pub give:BTreeMap<String,u16>,
    pub lines:BTreeMap<String,Line>,
}
impl Default for Interaction{
    fn default()->Self{Self{prompt:"Interact".into(),radius:2.2,priority:0,face_target:false,automatic:false,
        requires:vec![],cost:Default::default(),give:Default::default(),lines:Default::default()}}
}
#[derive(Clone,Debug)]
pub struct Target{
    pub entity:String,pub name:String,pub pos:Pos,pub interaction:Interaction,
}
#[derive(Clone,Debug)]
pub struct Level{
    pub area:[Pos;2],pub actor:String,pub start:Pos,pub avatar:Player,
    pub goal:Pos,pub end:Objective,pub goal_name:String,pub targets:Vec<Target>,
    pub components:BTreeMap<String,Value>,
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="camelCase")]
pub struct Walker{
    pub id:String,pub p:Pos,pub prev:Pos,pub dir:Pos,pub walked:u32,
    pub path:VecDeque<Pos>,pub steer:Pos,pub blocked:Option<u32>,pub contacts:Vec<String>,
    pub completed:BTreeSet<String>,pub inventory:BTreeMap<String,u16>,
    pub dialogue:Option<(String,String)>,pub cooldown:u32,pub dash:u32,
    pub in_goal:bool,pub sensors:BTreeSet<String>,
}
fn require(test:bool,why:impl Into<String>)->Result<()>{
    if test{Ok(())}else{Err(why.into())}
}
fn items(data:&BTreeMap<String,u16>)->Result<()>{
    require(data.len()<=32&&data.iter().all(|(id,n)|valid_id(id)&&*n>0&&*n<=999),"use 1..999 per named item, up to 32 item types")
}
fn check_dialogue(x:&Interaction)->Result<()>{
    items(&x.cost)?;items(&x.give)?;
    if x.lines.is_empty(){return Ok(())}
    require(!x.automatic&&x.lines.len()<=64&&x.lines.contains_key("start"),"dialogue needs a start line, manual interaction and at most 64 lines")?;
    let mut exit=BTreeSet::new();
    let mut visited=BTreeSet::new();
    let mut queue=vec!["start"];
    while let Some(id)=queue.pop(){
        if !visited.insert(id){continue}
        let line=x.lines.get(id).ok_or_else(||format!("missing dialogue line {id}"))?;
        require(valid_id(id)&&!line.text.trim().is_empty()&&line.text.len()<=1024&&(1..=8).contains(&line.choices.len()),"invalid dialogue line or choice count")?;
        for choice in &line.choices{
            require(!choice.label.trim().is_empty()&&choice.label.len()<=128,"invalid dialogue choice")?;
            items(&choice.give)?;items(&choice.cost)?;
            if let Some(next)=&choice.next{
                require(choice.give.is_empty()&&choice.cost.is_empty(),"only final choices can change inventory")?;
                queue.push(next)
            }else{exit.insert(id);}
        }
    }
    require(visited.len()==x.lines.len(),"unreachable dialogue line")?;
    loop{
        let n=exit.len();
        for (id,line) in &x.lines{
            if line.choices.iter().any(|c|c.next.as_deref().is_some_and(|next|exit.contains(next))){exit.insert(id);}
        }
        if exit.len()==n{break}
    }
    require(exit.len()==visited.len(),"dialogue cycle with no exit")
}
impl Project{
    /// An empty workspace remains editable. Combining a player and a goal makes it playable.
    pub fn level(&self)->Result<Option<Level>>{
        let special=|e:&&Entity|{let c=&e.components;c.player.is_some()||c.goal.is_some()||c.walkable.is_some()||c.interaction.is_some()};
        if !self.scene.entities.iter().any(|e|special(&e)){return Ok(None)}
        require(self.game.armies.is_empty(),"use Player or battle formations in a scene")?;
        let mut actor=None;let mut area=None;let mut goal=None;let mut targets=Vec::new();
        for e in self.scene.entities.iter().filter(special){
            let c=&e.components;
            let q=self.position(e);
            require(q[0].abs()<=52.&&q[2].abs()<=52.,format!("{} is outside the playable world",e.id))?;
            let pos=Pos::metres(q[0],q[2]);
            if let Some(spec)=&c.player{
                require(actor.is_none()&&e.parent.is_none()&&c.collider.is_none(),"expected one root player with a motor, no extra Collider")?;
                require((0.5..=12.).contains(&spec.speed)&&(0.15..=1.5).contains(&spec.radius)&&valid_color(&spec.color),"invalid player speed, radius or color")?;
                require(spec.dash_ticks<=180&&spec.recharge_ticks>=spec.dash_ticks&&spec.recharge_ticks<=3600,"invalid ability duration or recharge")?;
                items(&spec.inventory)?;
                actor=Some((e,pos,spec));
            }
            if let Some(plane)=&c.walkable{
                require(area.is_none()&&plane.size.iter().all(|v|(2.0..=104.).contains(v)),"expected one axis-aligned walkable area 2..104 m wide")?;
                let half=Pos::metres(plane.size[0]*0.5,plane.size[1]*0.5);
                require((pos-half).inside()&&(pos+half).inside(),"walkable bounds exceed the world")?;
                area=Some([pos-half,pos+half]);
            }
            if let Some(end)=&c.goal{
                require(goal.is_none()&&(0.25..=12.).contains(&end.radius)&&end.message.len()<=256,"expected one valid goal")?;
                goal=Some((e,pos,end));
            }
            if let Some(x)=&c.interaction{
                require((0.25..=12.).contains(&x.radius)&&!x.prompt.trim().is_empty()&&x.prompt.len()<=128&&targets.len()<128,"invalid interaction range, prompt or count")?;
                check_dialogue(x).map_err(|why|format!("{}: {why}",e.id))?;
                targets.push(Target{entity:e.id.clone(),pos,name:e.name.clone(),interaction:x.clone()})
            }
        }
        // Geometry and interaction nodes may be placed before the player is added.
        let Some((actor,start,avatar))=actor else{return Ok(None)};
        let (endpoint,goal,end)=goal.ok_or("missing Goal")?;
        require(avatar.goal==endpoint.id,format!("Player.goal must name {}",endpoint.id))?;
        let area=area.ok_or("add a Walkable area before placing the player")?;
        require(start.dist(goal)>(end.radius*100.)as i32,"spawn already inside the goal")?;
        let mut unlocked=BTreeSet::new();
        loop{
            let n=unlocked.len();
            for t in &targets{
                if t.interaction.requires.iter().all(|id|unlocked.contains(id)){
                    unlocked.insert(t.entity.clone());
                }
            }
            if n==unlocked.len(){break}
        }
        require(unlocked.len()==targets.len()&&end.requires.iter().all(|id|unlocked.contains(id)),"missing prerequisite or interaction cycle")?;
        targets.sort_by(|a,b|b.interaction.priority.cmp(&a.interaction.priority).then_with(||a.entity.cmp(&b.entity)));
        let level=Level{area,actor:actor.id.clone(),start,avatar:avatar.clone(),goal,end:end.clone(),goal_name:endpoint.name.clone(),targets,components:actor.components.custom.clone()};
        Ok(Some(level))
    }
}
impl Level{
    pub fn radius(&self)->i32{(self.avatar.radius*100.).round()as i32}
    pub fn speed(&self)->i32{(self.avatar.speed*100./60.).round().max(1.)as i32}
    pub fn start(&self,nav:&Navigation)->Result<Walker>{
        let radius=self.radius();
        require(nav.valid(self.start,radius),"player spawn overlaps a collider or boundary")?;
        require(nav.path(self.start,self.goal,radius).is_some(),"no clear path from spawn to goal")?;
        for target in &self.targets{
            if nav.path(self.start,target.pos,radius).is_none(){
                let mut found=false;
                for i in 0..16{
                    let angle=i as f32*std::f32::consts::TAU/16.;
                    let offset=Pos::metres(angle.cos()*target.interaction.radius*0.92,angle.sin()*target.interaction.radius*0.92);
                    let at=target.pos+offset;
                    if nav.path(self.start,at,radius).is_some()&&nav.sight(at,target.pos,&target.entity){found=true;break}
                }
                require(found,format!("interaction {} cannot be reached",target.entity))?;
            }
        }
        Ok(Walker{id:self.actor.clone(),p:self.start,prev:self.start,dir:Pos(0,-1000),walked:0,path:VecDeque::new(),
            steer:Pos::ZERO,blocked:None,contacts:vec![],completed:BTreeSet::new(),inventory:self.avatar.inventory.clone(),dialogue:None,cooldown:0,dash:0,
            in_goal:false,sensors:BTreeSet::new()})
    }
}
impl Walker{
    fn spend(&mut self,cost:&BTreeMap<String,u16>,give:&BTreeMap<String,u16>)->std::result::Result<(),&'static str>{
        let mut next=self.inventory.clone();
        for(k,qty)in cost{
            let value=next.get(k).copied().unwrap_or_default().checked_sub(*qty).ok_or("needs_item")?;
            if value==0{next.remove(k);}else{next.insert(k.clone(),value);}
        }
        for(k,qty)in give{
            let n=next.entry(k.clone()).or_default();
            *n=n.checked_add(*qty).filter(|v|*v<=999).ok_or("inventory_full")?;
        }
        if next.len()>32{return Err("inventory_full")}
        self.inventory=next;Ok(())
    }
    pub fn eligible(&self,target:&Target,nav:&Navigation)->std::result::Result<(),&'static str>{
        let i=&target.interaction;
        if self.completed.contains(&target.entity){return Err("already_used")}
        if self.p.dist(target.pos)>(i.radius*100.).round()as i32{return Err("out_of_range")}
        if i.face_target&&(target.pos-self.p).dot(self.dir)<0{return Err("not_facing")}
        if !nav.sight(self.p,target.pos,&target.entity){return Err("obstructed")}
        if !i.requires.iter().all(|key|self.completed.contains(key)){return Err("prerequisite")}
        if i.cost.iter().any(|(k,v)|self.inventory.get(k).copied().unwrap_or_default()<*v){return Err("needs_item")}
        Ok(())
    }
    fn candidate<'a>(&self,level:&'a Level,nav:&Navigation,requested:Option<&str>)->std::result::Result<&'a Target,&'static str>{
        if let Some(id)=requested{
            let t=level.targets.iter().find(|t|t.entity==id).ok_or("unknown_interaction")?;
            self.eligible(t,nav)?;
            Ok(t)
        }else{
            level.targets.iter().filter(|t|!t.interaction.automatic&&self.eligible(t,nav).is_ok())
                .min_by_key(|t|(std::cmp::Reverse(t.interaction.priority),t.pos.dist(self.p),&t.entity)).ok_or("no_interaction")
        }
    }
    fn use_target(&mut self,target:&Target,choice:Option<&OptionLine>,tick:u32,events:&mut Vec<Event>)->std::result::Result<(),&'static str>{
        let i=&target.interaction;
        let id=&target.entity;
        if let Some(next)=choice.and_then(|item|item.next.as_deref()).or_else(||(choice.is_none()&&!i.lines.is_empty()).then_some("start")){
            self.dialogue=Some((id.clone(),next.into()));self.path.clear();self.steer=Pos::ZERO;
            events.push(Event::new(tick,"dialogue.line",None,None,None,&format!("{id}/{next}")));
            return Ok(())
        }
        // Apply both costs only after the choice is confirmed. Nothing is reserved by an open panel.
        let mut transaction=self.clone();
        transaction.spend(&i.cost,&i.give)?;
        if let Some(c)=choice{transaction.spend(&c.cost,&c.give)?}
        self.inventory=transaction.inventory;
        self.dialogue=None;self.completed.insert(id.clone());
        events.push(Event::new(tick,"interaction.completed",None,None,None,id));
        Ok(())
    }
    fn accept(&mut self,c:&Command,tick:u32,level:&Level,nav:&Navigation,events:&mut Vec<Event>)->std::result::Result<(),&'static str>{
        if c.seat!=0{return Err("no_control")}
        if !c.groups.is_empty(){return Err("unknown_group")}
        if self.dialogue.is_some()&&!matches!(c.action,Action::Choose|Action::Cancel){return Err("in_dialogue")}
        match c.action{
            Action::Move=>{
                let destination=c.point.ok_or("invalid_goal")?;
                let start=if c.append{self.path.back().copied().unwrap_or(self.p)}else{self.p};
                if !destination.inside(){return Err("outside_map")}
                let path=nav.path(start,destination,level.radius()).ok_or("invalid_goal")?;
                if !c.append{self.path.clear()}
                if path.len()+self.path.len()>128{return Err("queue_full")}
                self.path.extend(path);self.steer=Pos::ZERO;self.blocked=None
            }
            Action::Walk=>{
                let direction=c.facing.ok_or("invalid_facing")?;
                if !direction.inside(){return Err("invalid_facing")}
                self.steer=direction.norm(DIR);self.path.clear();self.blocked=None
            }
            Action::Hold|Action::Cancel=>{
                self.path.clear();self.steer=Pos::ZERO;self.blocked=None;
                if self.dialogue.take().is_some(){events.push(Event::new(tick,"dialogue.canceled",None,None,None,"cancel"))}
            }
            Action::Use=>{
                let t=self.candidate(level,nav,c.entity.as_deref())?;
                self.use_target(t,None,tick,events)?
            }
            Action::Choose=>{
                let (key,line)=self.dialogue.as_ref().ok_or("no_dialogue")?;
                let t=self.candidate(level,nav,Some(key))?;
                let choice=t.interaction.lines.get(line).and_then(|v|v.choices.get(c.target?)).ok_or("unknown_option")?;
                self.use_target(t,Some(choice),tick,events)?
            }
            Action::Dash=>{
                if self.cooldown>0{return Err("cooldown")}
                if level.avatar.dash_ticks==0{return Err("ability_disabled")}
                self.dash=level.avatar.dash_ticks;self.cooldown=level.avatar.recharge_ticks;
                events.push(Event::new(tick,"ability.started",None,None,None,"dash"))
            }
            _=>return Err("unknown_action")
        }
        Ok(())
    }
    fn move_step(&mut self,level:&Level,nav:&Navigation,tick:u32,events:&mut Vec<Event>){
        self.prev=self.p;
        let radius=level.radius();
        let speed=level.speed()*if self.dash>0{2}else{1};
        let request=if let Some(next)=self.path.front(){self.p.toward(*next,speed)-self.p}else{self.steer.norm(speed)};
        self.contacts.clear();
        if request!=Pos::ZERO{
            self.dir=request.norm(DIR);
            let (land,hits)=nav.sweep(self.p,request,radius);
            self.contacts=hits;self.p=land;
            self.walked+=self.p.dist(self.prev)as u32;
            if land==self.prev{
                if self.blocked.is_none(){self.blocked=Some(tick);events.push(Event::new(tick,"player.blocked",None,None,None,&self.contacts.join(",")))}
            }else{self.blocked=None}
        }
        if self.path.front()==Some(&self.p){
            self.path.pop_front();if self.path.is_empty(){events.push(Event::new(tick,"player.arrived",None,None,None,&self.id))}
        }
        self.cooldown=self.cooldown.saturating_sub(1);self.dash=self.dash.saturating_sub(1);
        for zone in &nav.sensors{
            let inside=zone.contains(self.p,radius);
            let change=if inside&&self.sensors.insert(zone.id.clone()){Some("trigger.enter")}else if !inside&&self.sensors.remove(&zone.id){Some("trigger.exit")}else{None};
            if let Some(kind)=change{events.push(Event::new(tick,kind,None,None,None,&zone.id))}
        }
    }
    pub fn summary(&self,level:&Level,nav:&Navigation)->Value{
        let prompt=self.candidate(level,nav,None).ok().map(|t|json!({"id":t.entity,"prompt":t.interaction.prompt}));
        let choices=level.targets.iter().filter(|t|self.p.dist(t.pos)<=1400||level.end.requires.contains(&t.entity))
            .map(|t|json!({"entity":t.entity,"name":t.name,"position":t.pos.xy(),"reason":self.eligible(t,nav).err(),"automatic":t.interaction.automatic,
                "distanceCm":self.p.dist(t.pos),"priority":t.interaction.priority,"completed":self.completed.contains(&t.entity)})).collect::<Vec<_>>();
        let dialogue=self.dialogue.as_ref().and_then(|(k,id)|{
            let t=level.targets.iter().find(|t|t.entity==*k)?;
            Some(json!({"name":t.name,"line":id,"node":t.interaction.lines.get(id)?}))
        });
        json!({"actor":self,"position":self.p.xy(),"prompt":prompt,"choices":choices,"dialogue":dialogue,
            "goal":{"position":level.goal.xy(),"id":level.avatar.goal,"name":level.goal_name,"message":level.end.message,
                "distanceCm":self.p.dist(level.goal),"requires":level.end.requires,"inside":self.in_goal}})
    }
}
impl State{
    pub(crate) fn walk_turn(&mut self,commands:&[Command],nav:&Navigation,policy:&mut impl OrderPolicy,temp:&mut Scratch)->Result<Step>{
        let level=nav.level.as_ref().ok_or("no player level")?;
        let tick=self.tick+1;
        let mut w=self.walker.as_ref().ok_or("missing walker")?.clone();
        let mut out=Step::default();
        let mut count=0;
        // Resolve against a private copy. Even code invoked by an automatic trigger
        // can throw without leaking a movement, receipt, item, event or random draw.
        let mut attempt=|actor:&mut Walker,input:&Command,auto:bool,out:&mut Step|->Result<()>{
            let mut staged=actor.clone();let mut events=vec![];
            let possible=staged.accept(input,tick,level,nav,&mut events);
            let mut facts=level.components.clone();
            facts.insert("journey".into(),json!({"inventory":actor.inventory,"completed":actor.completed,
                "entity":input.entity,"position":actor.p,"point":input.point,"choice":input.target,"dialogue":actor.dialogue,
                "automatic":auto,"sensors":actor.sensors}));
            let intent=Intent{id:0,seat:input.seat,owner:0,formation:&actor.id,active:true,valid_goal:possible.is_ok(),
                action:input.action.name(),cooldown:actor.cooldown,queue_size:actor.path.len(),append:input.append,
                tick,morale:100,components:&facts};
            let answer=policy.decide(&[intent])?.into_iter().next().ok_or("missing verdict")?;
            let reason=possible.err().map(str::to_owned).unwrap_or(answer.result);
            let allowed=reason=="accept";
            if allowed{*actor=staged;out.events.extend(events);count+=1;}
            if !auto{
                out.receipts.push(Receipt{tick,id:input.id.clone(),groups:vec![],accepted:allowed,reason:reason.clone(),per_group:vec![]});
                out.events.push(Event::new(tick,if allowed{"action.accepted"}else{"action.rejected"},None,None,None,
                    if allowed{input.action.name()}else{&reason}));
            }
            Ok(())
        };
        temp.measure(1);
        for c in commands{attempt(&mut w,c,false,&mut out)?}
        temp.measure(2);temp.measure(3);
        w.move_step(level,nav,tick,&mut out.events);
        temp.measure(4);
        if w.dialogue.is_none(){
            for t in &level.targets{
                if t.interaction.automatic&&w.eligible(t,nav).is_ok(){
                    let auto=Command{action:Action::Use,entity:Some(t.entity.clone()),..Default::default()};
                    attempt(&mut w,&auto,true,&mut out)?;
                }
            }
        }
        temp.measure(5);
        let was_inside=w.in_goal;
        w.in_goal=w.p.dist(level.goal)<=(level.end.radius*100.).round()as i32;
        if was_inside!=w.in_goal{
            out.events.push(Event::new(tick,if w.in_goal{"goal.entered"}else{"goal.left"},None,None,None,&level.avatar.goal))
        }
        let success=w.in_goal&&level.end.requires.iter().all(|k|w.completed.contains(k));
        self.walker=Some(w);
        self.tick=tick;self.orders+=count;
        if success||tick>=self.limit{
            let reason=if success{"goal"}else{"time_limit"};
            self.result=Some(MatchEnd{winner:success.then_some(0),reason:reason.into(),tick,active:vec![1]});
            out.events.push(Event::new(tick,"match.ended",None,None,None,reason));
        }
        Ok(out)
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn project()->Project{
        let mut p=fixtures::example();
        p.kits.clear();p.game.armies.clear();p.game.requirements.clear();
        p.scene.entities=serde_json::from_value(json!([
            {"id":"meadow","name":"Meadow","components":{"Walkable":{"size":[26,26]}}},
            {"id":"courier","name":"Courier","components":{"Transform":{"translation":[0,0,6]},"Player":{"goal":"gate","inventory":{"ticket":1}}}},
            {"id":"gate","name":"Gate","components":{"Transform":{"translation":[0,0,-6]},"Goal":{"requires":["station"]}}},
            {"id":"oak","name":"Tree","components":{"Collider":{"radius":1.2}}},
            {"id":"station","name":"Station","components":{"Transform":{"translation":[1,0,6]},"Interaction":{"prompt":"Knock","cost":{"ticket":1},
             "lines":{"start":{"text":"Where?","choices":[{"label":"Village","give":{"map":1}},{"label":"City","cost":{"token":3}}]}}}}}
        ])).unwrap();
        p
    }
    fn play(p:&Project)->Run{Run::new(p,&cook_rules(&p.scripts["orders"]).unwrap(),41,0).unwrap()}
    fn command(r:&mut Run,id:&str,action:Action,choice:Option<usize>){
        r.enqueue(Command{id:id.into(),action,target:choice,..Default::default()}).unwrap();
        r.step().unwrap()
    }
    #[test]fn cancel_spend_finish(){
        let p=project();let mut r=play(&p);
        command(&mut r,"begin",Action::Use,None);
        command(&mut r,"cancel",Action::Cancel,None);
        command(&mut r,"retry",Action::Use,None);
        command(&mut r,"invalid",Action::Choose,Some(1));
        let w=r.state.walker.as_ref().unwrap();
        assert_eq!(w.inventory["ticket"],1);assert!(w.dialogue.is_some());assert!(w.completed.is_empty());
        assert_eq!(r.receipts.last().unwrap().reason,"needs_item");
        command(&mut r,"map",Action::Choose,Some(0));
        command(&mut r,"again",Action::Use,None);
        assert!(!r.receipts.last().unwrap().accepted);
        let w=r.state.walker.as_ref().unwrap();
        assert_eq!(w.inventory,BTreeMap::from([("map".into(),1)]));
        r.enqueue(Command{id:"leave".into(),action:Action::Move,point:Some(Pos(0,-600)),..Default::default()}).unwrap();
        let save=r.recording();
        for _ in 0..400{
            if r.state.result.is_some(){break}
            r.step().unwrap();
            assert!(r.nav.valid(r.state.walker.as_ref().unwrap().p,38));
        }
        assert_eq!(r.state.result.as_ref().unwrap().reason,"goal");
        let end=r.recording();r.restore(&save).unwrap();r.advance(400).unwrap();
        assert_eq!(end,r.recording())
    }
    #[test]fn staging_and_constraints(){
        let mut p=project();
        p.scripts.insert("orders".into(),"return {orders(requests){return requests.map(x=>{ if(x.action==='choose') throw Error('stopped'); return {id:x.id,result:'accept'} })}}".into());
        let mut r=play(&p);
        command(&mut r,"talk",Action::Use,None);
        r.enqueue(Command{id:"entry".into(),action:Action::Choose,target:Some(0),..Default::default()}).unwrap();
        let before=r.recording();
        assert!(r.step().is_err());assert_eq!(before,r.recording());
        p.scene.entities[1].components.transform.translation=[0.,0.,0.];
        assert!(Run::new(&p,&cook_rules(&p.scripts["orders"]).unwrap(),41,0).is_err());
        p.scene.entities[1].components.player.as_mut().unwrap().goal="missing".into();
        assert!(p.validate().is_err());
        let n=Navigation::cook(&project());
        let (p,hits)=n.sweep(Pos(0,400),Pos(0,-800),38);
        assert!(p.1>=158&&n.valid(p,38));assert_eq!(hits,vec!["oak"]);
    }
}
