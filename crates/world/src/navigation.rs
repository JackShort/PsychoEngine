pub mod walk;
use crate::Project;
use serde::{Serialize,Deserialize};
use std::ops::{Add,Sub,Neg};
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// Ground positions in centimetres. Normals are scaled by 1,000.
#[derive(Debug,Copy,Clone,Default,PartialEq,Eq,Hash,Serialize,Deserialize)]
pub struct Pos(pub i32,pub i32);
impl Add for Pos{type Output=Self;fn add(self,r:Self)->Self{Self(self.0+r.0,self.1+r.1)}}
impl Sub for Pos{type Output=Self;fn sub(self,r:Self)->Self{Self(self.0-r.0,self.1-r.1)}}
impl Neg for Pos{type Output=Self;fn neg(self)->Self{Self(-self.0,-self.1)}}
pub const BOUND:i32=5200;
impl Pos{
 pub const ZERO:Pos=Pos(0,0);
 pub fn metres(x:f32,z:f32)->Pos{Pos((x*100.).round() as i32,(z*100.).round() as i32)}
 pub fn xy(self)->[f32;2]{[self.0 as f32*0.01,self.1 as f32*0.01]}
 pub fn dot(self,b:Pos)->i32{self.0*b.0+self.1*b.1}
 pub fn len2(self)->i32{self.dot(self)}
 pub fn len(self)->i32{self.len2().isqrt()}
 pub fn dist(self,b:Pos)->i32{(self-b).len()}
 pub fn scale(self,n:i32,d:i32)->Pos{
    fn div(x:i32,n:i32,d:i32)->i32{let v=x as i64*n as i64;((v+v.signum()*d as i64/2)/d as i64)as i32}
    Pos(div(self.0,n,d),div(self.1,n,d))
 }
 pub fn norm(self,n:i32)->Pos{let len2=self.len2() as i64;if len2==0{return Pos::ZERO}self.scale(n*100,(len2*10000).isqrt()as i32)}
 pub fn right(self)->Pos{Pos(-self.1,self.0)}
 pub fn toward(self,r:Pos,max:i32)->Pos{let delta=r-self; if delta.len2()<=max*max {r} else {self+delta.norm(max)} }
 pub fn inside(self)->bool{(-BOUND..=BOUND).contains(&self.0)&&(-BOUND..=BOUND).contains(&self.1)}
 pub fn clamp(self)->Pos{Pos(self.0.clamp(-BOUND,BOUND),self.1.clamp(-BOUND,BOUND))}
 pub fn lane(self,n:i32)->Self {match n.rem_euclid(4){0=>self,1=>self.right(),2=>-self,_=>-self.right()}}
}

#[derive(Clone,Debug)]
pub struct Disc{pub id:String,pub center:Pos,pub radius:i32}
impl Disc{
 pub fn contains(&self,p:Pos,r:i32)->bool{(self.center-p).len2()<(self.radius+r).pow(2)}
 pub fn cuts(&self,a:Pos,b:Pos,r:i32)->bool{
    let v=b-a;let n=v.len2();let d=(self.center-a).dot(v);
    if d<=0{return self.contains(a,r)}if d>=n{return self.contains(b,r)}
    self.contains(a+v.scale(d,n),r)
 }
}

/// The static collider field is immutable for a run. A changed field starts a new build.
#[derive(Clone,Default,Debug)]
pub struct Navigation {pub stage:Option<std::sync::Arc<crate::Stage>>,pub ground:Ground,pub solids:Vec<Disc>,pub sensors:Vec<Disc>}
const TILE:i32=150;
const W:i32=(BOUND*2/TILE)+1;
const NN:usize=(W*W)as usize;
fn centre(i:usize)->Pos{let r=i as i32;Pos(r%W*TILE-BOUND+25,r/W*TILE-BOUND+25)}
fn addr(p:Pos)->usize{(((p.1+BOUND)/TILE).clamp(0,W-1)*W+((p.0+BOUND)/TILE).clamp(0,W-1)) as usize}
impl Navigation {
    pub fn cook(p:&Project)->Self{
        Self::cook_with_plugins(p,std::sync::Arc::new(crate::plugin::global_sim_registry()))
    }
    pub fn cook_with_plugins(p:&Project,plugins:std::sync::Arc<crate::plugin::PluginRegistry>)->Self{
        let ground=Self::clearance(p,&plugins);
        let stage=p.game.play.as_ref().map(|_|std::sync::Arc::new(crate::Stage::from_project_with_plugins(p,plugins)));
        let mut nav=Self{ground,stage,..Default::default()};
        nav.add_discs(p.scene.entities.iter().filter(|e|e.components.collider.is_some()).map(|e|(e,p.position(e))));nav
    }
    fn clearance(p:&Project,plugins:&crate::plugin::PluginRegistry)->Ground{
        let water=(!p.game.plugin_configs.is_empty()).then(||plugins.build_static_water_field(p,None)).flatten();
        Ground::new(p.game.terrain().clone(),p.game.environment.water_y,water)
    }
    /// The discs of another scene, and its clearance if the ground is another one too.
    pub(crate) fn follow_scene(&mut self,p:&Project,moved:bool){
        if moved{self.ground=Self::clearance(p,&crate::plugin::global_sim_registry())}
        self.solids.clear();self.sensors.clear();
        self.add_discs(p.scene.entities.iter().filter(|e|e.components.collider.is_some()).map(|e|(e,p.position(e))));
    }
    /// Add the disc of each entity with a `Collider` at the position given with it.
    pub(crate) fn add_discs<'a>(&mut self,entities:impl Iterator<Item=(&'a crate::Entity,[f32;3])>){
        for (e,[x,_,z]) in entities{
            let Some(c)=&e.components.collider else{continue};
            if x.abs()>110.||z.abs()>110.{continue}
            let d=Disc{id:e.id.clone(),center:Pos::metres(x,z),radius:(c.radius*100.).round()as i32};
            if c.sensor{self.sensors.push(d)}else{self.solids.push(d)}
        }
        self.solids.sort_by(|a,b|a.id.cmp(&b.id));self.sensors.sort_by(|a,b|a.id.cmp(&b.id));
    }
    pub fn includes(&self,p:Pos,r:i32)->bool{
        p.inside()&&self.ground.get().is_none_or(|g|g.allows(p,r))
    }
    pub fn sight(&self,a:Pos,b:Pos,except:&str)->bool{
        self.solids.iter().all(|d|d.id==except||!d.cuts(a,b,0))
    }
    pub fn clear(&self,a:Pos,b:Pos,r:i32)->bool{
        self.includes(a,r)&&self.includes(b,r)&&self.ground.get().is_none_or(|g|g.segment(a,b,r))&&self.solids.iter().all(|d|!d.cuts(a,b,r))
    }
    pub fn separate(&self,p:Pos,r:i32)->Pos{
        let mut p=p.clamp();
        for d in &self.solids{
            if d.contains(p,r){
                let v=p-d.center;
                let n=if v==Pos::ZERO{Pos(1,0)}else{v};
                p=(d.center+n.norm(d.radius+r+2)).clamp();
            }
        }
        p
    }
    pub fn valid(&self,p:Pos,r:i32)->bool{self.includes(p,r)&&self.solids.iter().all(|d|!d.contains(p,r))}
    /// Sparse, smoothed path over an eight-connected grid. Tie breaks are stable cell IDs.
    pub fn path(&self,a:Pos,b:Pos,r:i32)->Option<Vec<Pos>>{
        if !self.valid(b,r){return None}
        let a=self.separate(a,r);
        if self.clear(a,b,r){return Some(vec![b])}
        let mut cost=vec![i32::MAX;NN];let mut prev=vec![usize::MAX;NN];
        let mut open=BinaryHeap::new();
        let start=addr(a);
        cost[start]=0;
        open.push(Reverse((a.dist(b),0i32,start)));
        while let Some(Reverse((_,d,i)))=open.pop(){
            if d>cost[i]{continue}
            let p=if i==start{a}else{centre(i)};
            if self.clear(p,b,r){
                let mut trail=vec![b,p];let mut j=i;
                while j!=start{j=prev[j];trail.push(if j==start{a}else{centre(j)})}
                trail.reverse();
                let mut out=Vec::new(); let mut j=0;
                for k in 2..trail.len(){if !self.clear(trail[j],trail[k],r){out.push(trail[k-1]);j=k-1;}}
                out.push(b);return Some(out)
            }
            for offset in [-W-1,-W,-W+1,-1,1,W-1,W,W+1]{
                let to=(i as i32+offset)as usize;
                if to>=NN{continue}
                let q=centre(to);
                if (centre(i).0-q.0).abs()>TILE{continue}
                let next=d+p.dist(q);
                if next<cost[to]&&self.clear(p,q,r){
                    prev[to]=i;cost[to]=next;open.push(Reverse((next+q.dist(b),next,to)))
                }
            }
        }None
    }
}

#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn grid(){
    let n=Navigation{stage:None,ground:Default::default(),solids:vec![Disc{id:"rock".into(),center:Pos::ZERO,radius:220}],sensors:vec![]};
    let a=Pos(-500,0);let b=Pos(500,0);
    assert!(n.path(a,Pos::ZERO,50).is_none());
    let path=n.path(a,b,50).unwrap();assert_eq!(path.last(),Some(&b));assert!(path.len()>=2);
    let mut current=a;
    for t in path{assert!(n.clear(current,t,50));current=t}
 }
}
/// Grounded circle sweep on the XZ plane. Split a move into short contacts, try
/// a tangent at round blockers, then clip the remaining axes at area boundaries.
/// Each accepted piece also receives an analytic segment test to prevent tunneling.
impl Navigation{
    pub fn sweep(&self,start:Pos,delta:Pos,radius:i32)->(Pos,Vec<String>){
        let mut touches=std::collections::BTreeSet::new();
        let mut p=start;
        let steps=((delta.len()+4)/5).max(1);
        for i in 0..steps{
            let part=delta.scale(i+1,steps)-delta.scale(i,steps);
            if self.clear(p,p+part,radius){p=p+part;continue}
            let mut slide=part;
            if !self.includes(p+part,radius){
                let surface=self.ground.get().is_some_and(|g|!g.allows(p+part,radius));
                touches.insert(if surface{"terrain"}else{"boundary"}.into());
            }
            for collider in &self.solids{
                if !collider.cuts(p,p+part,radius){continue}
                touches.insert(collider.id.clone());
                let n=(p-collider.center).norm(1000);
                let speed=slide.dot(n);
                if speed<0{slide=slide-n.scale(speed,1000000)}
            }
            let axes=[slide,Pos(part.0,0),Pos(0,part.1)];
            if let Some(free)=axes.into_iter().filter(|v|v.dot(part)>0&&self.clear(p,p+*v,radius)).max_by_key(|v|v.dot(part)){
                p=p+free
            }
        }
        (p,touches.into_iter().collect())
    }
}
type Water=Option<Box<dyn crate::plugin::services::WaterField>>;
/// The clearance of a scene's ground, baked when somebody first asks for it. That takes longer than
/// all else that a streamed world does when its origin moves, and most games never ask.
#[derive(Clone,Default)]
pub struct Ground(Option<std::sync::Arc<Source>>);
struct Source{terrain:crate::Terrain,water_y:f32,water:Water,baked:std::sync::OnceLock<Option<Clearance>>}
impl Ground{
    fn new(terrain:crate::Terrain,water_y:f32,water:Water)->Self{
        Self(Some(std::sync::Arc::new(Source{terrain,water_y,water,baked:Default::default()})))
    }
    /// `None` if a walker can stand everywhere.
    pub fn get(&self)->Option<&Clearance>{
        let s=self.0.as_deref()?;
        s.baked.get_or_init(||Clearance::bake(&s.terrain,s.water_y,s.water.as_deref())).as_ref()
    }
}
impl std::fmt::Debug for Ground{
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{f.write_str("Ground")}
}
/// Baked clearance at 25 cm. Quantize elevation first so that collision queries
/// and pathfinding stay in integer space on both native and WebAssembly.
#[derive(Debug,Clone)]
pub struct Clearance{cm:Vec<u16>}
impl Clearance{
    const STEP:i32=25;
    const N:usize=(2*BOUND/Self::STEP+1)as usize;
    fn bake(t:&crate::Terrain,water_y:f32,water:Option<&dyn crate::plugin::services::WaterField>)->Option<Self>{
        use crate::{Landform,Water};
        const N:usize=Clearance::N;
        if t.form==Landform::Void||water.is_none()&&(t.legacy()||(t.form==Landform::Flat&&t.field.is_none()&&t.brushes.is_empty()&&t.water==Water::Dry)){return None}
        // Mean height and static dry boxes determine planning clearance.
        // Moving hulls and passing waves belong to the runtime queries.
        let level=(water_y*100.).round()as i32;
        let limit=(t.wade_depth*100.).round()as i32;
        let max=(t.max_grade*50.).round()as i32;
        let mut h=vec![0i32;N*N];
        for (k,y) in h.iter_mut().enumerate(){
            let x=(k%N)as f32*0.25-52.;
            let z=(k/N)as f32*0.25-52.;
            *y=(t.height(x,z)*100.).round()as i32;
        }
        let mut cm=vec![u16::MAX;N*N];
        for k in 0..h.len(){
            let dx=h[if k%N==0{k}else{k-1}]-h[if k%N==N-1{k}else{k+1}];
            let dz=h[k.saturating_sub(N).max(k%N)]-h[(k+N).min(N*N-N+k%N)];
            let flooded=if let Some(water)=water{
                let x=(k%N)as f32*0.25-52.;
                let z=(k/N)as f32*0.25-52.;
                water.rest_height(x,z).is_some_and(|w|h[k]<(w*100.).round()as i32-limit)
            }else{t.water==Water::Sea&&h[k]<level-limit};
            if dx*dx+dz*dz>max*max||flooded{cm[k]=0}
        }
        if !cm.contains(&0){return None}
        // Two chamfer sweeps. Diagonal cost is conservative at 35 cm.
        for _ in 0..2{
            for k in 0..cm.len(){
                let mut d=cm[k];
                if k%N>0{d=d.min(cm[k-1].saturating_add(25))}
                if k>=N{
                    d=d.min(cm[k-N].saturating_add(25));
                    if k%N>0{d=d.min(cm[k-N-1].saturating_add(35))}
                    if k%N<N-1{d=d.min(cm[k-N+1].saturating_add(35))}
                }
                cm[k]=d;
            }
            cm.reverse();
        }
        Some(Self{cm})
    }
    pub fn distance(&self,p:Pos)->i32{
        let p=p.clamp();
        let idx=|i:i32|((i+BOUND+12)/Self::STEP)as usize;
        self.cm[idx(p.0)+idx(p.1)*Self::N]as i32
    }
    fn allows(&self,p:Pos,r:i32)->bool{self.distance(p)>r+17}
    fn segment(&self,a:Pos,b:Pos,r:i32)->bool{
        let v=b-a;let count=(v.len()+11)/12;
        (1..count).all(|i|self.allows(a+v.scale(i,count),r))
    }
}
#[cfg(test)]
mod ground_tests{
    use super::*;
    use crate::{Terrain,Water,terrain::Brush};
    #[test]fn avoid_sea_and_respect_clearance(){
        let mut p=crate::fixtures::example();
        p.scene.entities.clear();
        p.game.terrain=Some(Terrain{water:Water::Sea,max_grade:3.,brushes:vec![Brush{center:[0.,0.],radius:4.,core:0.54,level:None,add:-1.25}],..Default::default()});
        let nav=Navigation::cook(&p);
        let (a,b)=(Pos(-600,0),Pos(600,0));
        assert!(!nav.clear(a,b,25));assert!(!nav.valid(Pos::ZERO,0));
        assert!(!nav.valid(Pos(400,0),180));
        let route=nav.path(a,b,39).unwrap();
        assert!(route.len()>=2);
        let mut current=a;for q in route{assert!(nav.clear(current,q,39));current=q}
        let (end,contacts)=nav.sweep(a,b-a,39);
        assert!(end.0<0&&contacts.iter().any(|id|id=="terrain"));
    }
    #[test]fn height_map_and_slope(){
        let mut p=crate::fixtures::example();p.scene.entities.clear();
        p.game.terrain=Some(Terrain{field:Some(crate::terrain::HeightField{origin:[-1.,-1.],spacing:1.,columns:3,rows:2,cm:vec![0,200,200,0,200,200]}),..Default::default()});
        let t=p.game.terrain();assert_eq!(t.height(-0.75,-0.4),0.5);assert_eq!(t.height(5.,0.2),2.);
        let nav=Navigation::cook(&p);
        assert!(!nav.valid(Pos(-50,0),0));assert!(nav.valid(Pos(70,0),25));
        assert_ne!(p.simulation_id(),{let mut q=p.clone();q.game.terrain.as_mut().unwrap().max_grade=3.;q.simulation_id()});
    }
}
