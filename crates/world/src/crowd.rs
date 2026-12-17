//! Predict movement from live ranks, then project body contacts in parallel.
//! The broad phase and all three solves use integer centimetres. A rider and
//! horse share one horizontal shape. Backpedalling does not turn the rig around.
use crate::{Action,Cells,FormationState,Navigation,Pos,Role,Soldier,State,DIR};

#[derive(Clone,Copy,Default)]
struct Body {
    centres:[Pos;4],
    count:usize,
    radius:i32,
    extent:i32,
    heading:Pos,
    stride:i32,
}

impl Body {
    fn new(mounted:bool,heading:Pos,stride:i32)->Self{
        if mounted {
            Self{centres:[-64,-14,36,86].map(|k|heading.scale(k,DIR)),count:4,
                 radius:60,extent:147,heading,stride}
        }else{
            Self{centres:[Pos::ZERO;4],count:1,radius:46,extent:46,heading,stride}
        }
    }
    fn push(self,other:&Self,delta:Pos,axis:usize)->Pos{
        let gap=self.radius+other.radius;
        if delta.len2()>=(self.extent+other.extent).pow(2){return Pos::ZERO}
        let mut nearest=gap*gap;
        let mut normal=Pos::ZERO;
        for &a in &self.centres[..self.count]{
            for &b in &other.centres[..other.count]{
                let d=delta+a-b;
                if d.len2()<nearest{nearest=d.len2();normal=d}
            }
        }
        if nearest==gap*gap{return Pos::ZERO}
        // Coincident roots have no geometric separating axis. Break ties by
        // pair identity, giving the two participants opposite corrections.
        if normal==Pos::ZERO{
            normal=if delta!=Pos::ZERO{delta}else{Pos(3,4).lane(axis as i32)};
        }
        normal.norm(((gap-nearest.isqrt()+1)/2).min(18))
    }
}

#[derive(Default)]
pub(crate) struct Crowd {
    cells:Cells, pairs:Vec<(usize,usize)>,ranks:Vec<usize>,
    bodies:Vec<Body>, next:Vec<Pos>, corrections:Vec<Pos>, contacts:Vec<u128>,
}

fn nearest(state:&State,g:&FormationState,u:&Soldier)->Option<(Pos,Role)>{
    if !g.in_contact||!g.ready()||g.role==Role::Siege||!matches!(g.goal.action,Action::Engage|Action::Advance|Action::Hold){
        return None
    }
    let other=&state.groups[g.focus?];
    let mut best=405*405;
    let mut result=None;
    for i in other.indices(){
        let target=&state.units[i];
        if !target.alive(){continue}
        let delta=target.p-u.p;
        if delta.len2()<best{
            best=delta.len2();
            result=Some((delta,other.role))
        }
    }
    result
}

impl Crowd{
    // Most ranks share an anchor route. A separated member may need a different
    // first corner if a static collider cuts it off from the group. Only a few
    // members can request pathfinding at a time, on staggered deterministic ticks.
    fn regroup(&mut self,state:&mut State,nav:&Navigation){
        if nav.solids.is_empty(){return}
        let count=state.units.len();
        let mut remaining=3usize;
        for k in 0..count{
            let i=(k+state.tick as usize*3)%count;
            let u=&mut state.units[i];
            if !u.alive(){continue}
            let g=&state.groups[u.group];
            if u.detour.is_some_and(|p|p.dist(u.p)<22)||g.last_order==state.tick{u.detour=None}
            if (i as u32+state.tick)%36!=0||remaining==0{continue}
            let r=if g.role==Role::Cavalry{72}else{42};
            let margin=(g.columns*g.spacing/2+130).clamp(305,635);
            if (u.p-g.anchor).len2()<=margin*margin||nav.clear(u.p,g.anchor,r){u.detour=None;continue}
            let end=nav.separate(g.anchor,r);
            remaining-=1;
            if let Some(path)=nav.path(u.p,end,r){
                u.detour=path.first().copied().filter(|q|*q!=end);
            }else{
                // At the intersection of two clearance circles there may be no
                // grid cell visible within a single step. Move out of the corner.
                u.detour=(0..8).map(|k|u.p+if k<4{Pos(78,0).lane(k)}else{Pos(55,55).lane(k)})
                    .filter(|q|nav.clear(u.p,*q,r)).max_by_key(|q|nav.solids.iter().map(|d|d.center.dist(*q)-d.radius).min());
            }
        }
    }
    fn predict(&mut self,state:&State,nav:&Navigation){
        let n=state.units.len();
        self.next.resize(n,Pos::ZERO);
        self.bodies.resize(n,Body::default());
        self.ranks.clear();self.ranks.resize(state.groups.len(),0);
        for (i,u) in state.units.iter().enumerate(){
            if !u.alive(){continue}
            let g=&state.groups[u.group];
            let rank=self.ranks[u.group];self.ranks[u.group]+=1;
            let mounted=g.role==Role::Cavalry;
            let max=g.speed()+if g.routing||mounted{3}else{2};
            let slot=u.detour.unwrap_or_else(||g.slot(rank));
            let (aim,facing,speed)=if let Some((delta,role))=nearest(state,g,u).filter(|_|u.detour.is_none()){
                let clearance=if mounted{146}else{49}+if role==Role::Cavalry{137}else{46}+14;
                let distance=delta.len();
                let error=distance-clearance;
                let approach=if error.abs()<=13{0}else{(error/7).clamp(-2,max)};
                let desired=if delta!=Pos::ZERO{delta.norm(DIR)}else{g.dir};
                (u.p+desired.scale(approach,DIR),desired,max)
            }else{
                let delta=slot-u.p;
                let desired=if delta.len2()>if mounted{80*80}else{35*35}{delta.norm(DIR)}else{g.dir};
                (slot,desired,max)
            };
            let turn=if facing.dot(u.dir)< -700_000{u.dir.right()}else{facing};
            let direction=u.dir.toward(turn,if mounted{64}else{110}).norm(DIR);
            let mut movement=u.p.toward(aim,speed)-u.p;
            // Keep turns readable. A mount slows and pivots before taking
            // another long stride. Allow short backward and sideways steps.
            if mounted && movement.len2()>9 && facing.dot(direction)<740_000 {
                movement=if facing.dot(direction)<0{Pos::ZERO}else{direction.scale(3,DIR)};
            }
            let old=u.p-u.prev;
            // Bound acceleration at stops and corners. Preserve exact contact
            // with a stationary slot and avoid a permanent rounding offset.
            let velocity=old.toward(movement,if mounted{2}else{3});
            let candidate=if movement!=Pos::ZERO&&(aim-u.p).len2()<=velocity.len2()&&velocity.dot(movement)>=0 {aim}else{u.p+velocity};
            self.next[i]=nav.separate(candidate,if mounted{72}else{42});
            self.bodies[i]=Body::new(mounted,direction,max);
        }
    }
    fn pairs(&mut self,units:&[Soldier]){
        self.cells.rebuild(units.len(),units.iter().enumerate().filter(|(_,m)|m.alive()).map(|(i,m)|(i,m.p)));
        self.pairs.clear();
        for (i,u) in units.iter().enumerate(){
            if !u.alive(){continue}
            let a=self.bodies[i];
            self.cells.visit(u.p,|j|{
                if j<=i{return}
                let b=self.bodies[j];
                let reach=a.extent+b.extent+a.stride+b.stride+12;
                if (u.p-units[j].p).len2()<reach*reach{self.pairs.push((i,j))}
            });
        }
    }
    fn project(&mut self,units:&[Soldier],nav:&Navigation){
        self.corrections.resize(units.len(),Pos::ZERO);
        for _ in 0..4{
            self.corrections.fill(Pos::ZERO);
            let mut any=false;
            for &(i,j) in &self.pairs{
                let d=self.next[i]-self.next[j];
                let push=self.bodies[i].push(&self.bodies[j],d,i*771+j);
                if push==Pos::ZERO{continue}
                self.corrections[i]=self.corrections[i]+push;
                self.corrections[j]=self.corrections[j]-push;
                any=true;
            }
            if !any{break}
            for (i,&f) in self.corrections.iter().enumerate(){
                if f==Pos::ZERO{continue}
                let b=self.bodies[i];
                let next=units[i].p.toward(self.next[i]+f,b.stride+4);
                self.next[i]=nav.separate(next,if b.count==4{72}else{42});
            }
        }
    }
    /// Wide formations may be face to face while their centres are still
    /// far apart. Collect each nearby pair once, after the corrected step.
    fn measure_contacts(&mut self,state:&State){
        self.contacts.clear();self.contacts.resize(state.groups.len(),0);
        for (i,u) in state.units.iter().enumerate(){
            let a=&state.groups[u.group];
            if !u.alive()||!a.ready(){continue}
            self.cells.visit(u.prev,|j|{
                if j<=i{return}
                let v=&state.units[j];
                let b=&state.groups[v.group];
                if a.owner==b.owner||!b.ready(){return}
                let reach=if a.role==Role::Cavalry{144}else{53}+if b.role==Role::Cavalry{144}else{53}+42;
                let radius=reach.min(a.range().max(b.range()));
                if (u.p-v.p).len2()<=radius*radius{
                    self.contacts[u.group]|=1<<v.group;
                    self.contacts[v.group]|=1<<u.group;
                }
            })
        }
    }
    pub(crate) fn touching(&self,i:usize,j:usize)->bool{
        self.contacts.get(i).is_some_and(|mask|mask & (1<<j)!=0)
    }
    pub(crate) fn advance(&mut self,state:&mut State,nav:&Navigation){
        self.regroup(state,nav);
        self.predict(state,nav);
        self.pairs(&state.units);
        self.project(&state.units,nav);
        for (i,u) in state.units.iter_mut().enumerate(){
            if !u.alive(){continue}
            u.prev=u.p;u.p=self.next[i];
            let len=(u.p-u.prev).len();
            if len>=2{u.walked=u.walked.wrapping_add(len as u32)}
            u.dir=self.bodies[i].heading;
            u.focus=state.groups[u.group].focus;
        }
        if state.tick%state.battle.contest_interval==0{self.measure_contacts(state)}
        for g in &mut state.groups {
            if g.active==0{continue}
            let sum=g.indices().filter(|&i|state.units[i].alive()).fold(Pos::ZERO,|sum,i|sum+state.units[i].p);
            g.center=sum.scale(1,g.active)
        }
    }
}
