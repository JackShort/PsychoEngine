//! World-space sprites and projected marks. A sample depends only on the authored
//! source, the presentation clock and the recent committed tick history.
use art::*;
use bytemuck::{Pod,Zeroable};
use serde_json::{json,Value};
use ::render::{gpu,lamps::Mount,rig::View,timing::Timer};
use super::emission;
use wgpu::{Buffer,BufferUsages as Usage,Device};

const VAPOR:u32=0;
const MOTE:u32=2;
const EMBER:u32=3;
const DROP:u32=4;
#[allow(dead_code)]
pub(crate) const RIBBON:u32=6;
#[allow(dead_code)]
pub(crate) const SPARK:u32=7;
const DEFAULT_CAPACITY:usize=3072;
const DEFAULT_AMBIENT_FLOOR:usize=16_384;
const COMPACT_AMBIENT_FLOOR:usize=1536;
#[derive(Clone,Copy)]
enum Kind{Mist,Smoke,Dust,Motes,Embers}
#[derive(Clone,Copy)]
struct Source{
    kind:Kind,pos:Vec3,color:Vec3,rate:f32,seed:u32,spread:f32
}
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Instance{pos:Vec4,color:Vec4,shape:Vec4}
pub struct Effects{
    pub buffer:Buffer,
    pub simulation:emission::Simulation,
    /// Sprites behind those of all emitters, for the sorted copies.
    pub spare:std::ops::Range<u32>,
    pub count:u32,
    sources:Vec<Source>,mounts:Vec<Mount>,
    data:Vec<Instance>,
    dropped:usize,
    emitted:usize,
    capacity:usize,
    per_source_limit:usize,
}
impl Effects{
    pub fn new(d:&Device,p:&world::Project,compact:bool)->Self{
        let mut mounts=Vec::new();
        let sources:Vec<Source>=p.scene.entities.iter().filter_map(|e|{
            let info=e.components.emitter.as_ref()?;
            if info.simulation.is_some(){return None}
            let kind=match info.kind.as_str(){
                "smoke"=>Kind::Smoke,"mist"=>Kind::Mist,"dust"=>Kind::Dust,"motes"=>Kind::Motes,"embers"=>Kind::Embers,_=>return None
            };
            let pos=scene::entity_matrix(p,e).w_axis.truncate();
            let seed=e.id.bytes().fold(43u32,|n,c|world::mix(n^(c as u32)));
            mounts.push(Mount::new(p,e));
            Some(Source{kind,pos,color:linear(to_rgb(&info.color)),rate:info.rate,spread:e.components.transform.scale[0],seed})
        }).collect();
        let mut ambient_demand:usize=0;
        for s in &sources{
            let life=match s.kind{Kind::Smoke=>6.5,Kind::Dust=>2.,Kind::Mist=>11.,Kind::Motes=>6.,Kind::Embers=>2.7};
            let rate=s.rate.max(0.)*if compact{0.65}else{1.};
            ambient_demand=ambient_demand.saturating_add((rate*life).ceil() as usize);
        }
        let budget=p.budgets().particles;
        let floor=if compact{COMPACT_AMBIENT_FLOOR}else{DEFAULT_AMBIENT_FLOOR};
        let weather_headroom=if compact{COMPACT_AMBIENT_FLOOR}else{DEFAULT_CAPACITY};
        let desired=ambient_demand.saturating_add(weather_headroom).max(floor);
        let simulation=emission::Simulation::new(d,p);
        let max_slots=(d.limits().max_storage_buffer_binding_size as usize/std::mem::size_of::<Instance>()).max(DEFAULT_CAPACITY);
        let reserved=(simulation.capacity as usize).saturating_add(simulation.sheet_capacity() as usize);
        let hw_ambient_max=max_slots.saturating_sub(reserved);
        let capacity=desired.min(budget.slots as usize).min(hw_ambient_max);
        let per_source_limit=(budget.per_emitter as usize).min(capacity);
        let spare=(capacity+simulation.capacity as usize).min(max_slots);
        let total_slots=(spare+simulation.sheet_capacity() as usize).max(1).min(max_slots);
        let buffer=gpu::empty(d,"effects",Usage::STORAGE|Usage::COPY_DST,total_slots*std::mem::size_of::<Instance>());
        Self{simulation,buffer,spare:spare as u32..total_slots as u32,count:0,sources,mounts,data:Vec::with_capacity(capacity.min(DEFAULT_AMBIENT_FLOOR)),dropped:0,emitted:0,capacity,per_source_limit}
    }
    /// Marks on the ground. They come first in the buffer.
    pub fn marks(&self)->u32{0}
    pub fn sprites(&self)->u32{self.count+self.simulation.count}
    pub fn airborne(&self)->bool{self.sprites()>self.marks()}
    pub fn bytes(&self)->usize{self.buffer.size()as usize+self.simulation.bytes()}
    pub fn report(&self,clock:Option<&Timer>)->Value{
        json!({"active":self.count,"budget":self.capacity,"culled":self.emitted-self.data.len()-self.dropped,"drops":self.dropped,
            "sources":self.sources.len(),"bytes":self.bytes(),"simulation":self.simulation.report(clock)})
    }
    #[allow(clippy::too_many_arguments)]
    fn add(&mut self,view:View,kind:u32,p:Vec3,r:f32,color:Vec3,opacity:f32,angle:f32,seed:f32,ratio:f32){
        self.emitted+=1;
        if opacity<0.002||!view.visible(p,r){return}
        let d2=p.distance_squared(view.eye);
        if d2<(r*1.22).powi(2)||d2>(view.px*r*2.2).powi(2){return}
        if self.data.len()>=self.capacity{self.dropped+=1;return}
        self.data.push(Instance{pos:p.extend(r),color:color.extend(opacity),shape:vec4(kind as f32,angle,seed,ratio)});
    }
    #[allow(clippy::too_many_arguments)]
    fn ambient(&mut self,state:&world::State,alpha:f32,view:View,time:f32,wind:f32,rain:f32,snow:f32){
        for idx in 0..self.sources.len(){
            let mut s=self.sources[idx];
            let mount=&self.mounts[idx];
            let mut opacity=1.;
            if let Some(pose)=state.presentation(&mount.root,alpha){
                if !pose.visible{continue}
                s.pos=mount.model(&pose).w_axis.truncate();
                if mount.direct&&let Some(e)=&pose.emitter{s.color=linear(to_rgb(&e.color));s.rate=e.rate}
                s.color*=Vec3::from_array(pose.tint)*pose.emission;
                opacity=pose.opacity;
            }
            if s.rate<=0.||!view.visible(s.pos,16.){continue}
            let life=match s.kind{Kind::Smoke=>6.5,Kind::Dust=>2.,Kind::Mist=>11.,Kind::Motes=>6.,Kind::Embers=>2.7};
            let rate=s.rate*if view.compact{0.65}else{1.};
            let current=time*rate;
            let count=(rate*life).ceil()as usize;
            let budget=count.min(self.per_source_limit);
            let skip=(count-budget)as f32;
            for k in 0..budget{
                let j=current.floor()as i32-(k as f32+skip*k as f32/budget as f32)as i32;
                let mut random=Dice::new(s.seed^world::mix(j as u32));
                let t=(current-j as f32)/rate;
                let x=(t/life).clamp(0.,1.);
                let seed=random.unit();
                let phase=seed*TAU;
                let drift=vec3(wind*0.62+random.f(-0.15,0.15),0.,wind*0.24+random.f(-0.22,0.22))*t;
                let around=vec3(random.f(-1.,1.),random.f(-0.3,1.2),random.f(-1.,1.))*s.spread;
                let fade=landscape::smooth(0.,0.095,x)*(1.-landscape::smooth(0.12,1.,x));
                let (kind,offset,r,a,ratio)=match s.kind{
                    Kind::Smoke=>(VAPOR,drift*landscape::smooth(0.,0.6,x)+Vec3::Y*(t*0.84)+around*0.19,0.28+2.23*x,0.212,0.944),
                    Kind::Dust=>(VAPOR,around*0.45+drift+Vec3::Y*t*0.33,0.54+x,0.239,0.69),
                    Kind::Mist=>(VAPOR,drift*0.52+around*vec3(1.,0.086,1.),2.55+seed*2.6,0.149,0.39),
                    Kind::Motes=>(MOTE,around+drift*0.12+vec3((phase+t).cos(),t*0.17,(phase+t).sin())*0.4,0.012+seed*0.027,0.73,1.),
                    Kind::Embers=>(EMBER,drift*0.42+around*0.18+Vec3::Y*t*(0.89+seed),0.019+seed*0.038,0.94,0.43),
                };
                self.add(view,kind,s.pos+offset,r,s.color,a*fade*opacity,phase+0.27*t,seed,ratio);
            }
        }
        if snow>0.004{
            let mut random=Dice::new(1048);
            let total=(snow*if view.compact{800.}else{1470.})as usize;
            for _ in 0..total{
                let seed=random.unit();
                let drift=0.31*(time*(0.54+seed)+seed*22.).sin();
                let p=vec3(random.unit(),random.unit(),random.unit())*18.+vec3(wind*0.5,-0.89-seed*1.1,0.14)*time+vec3(drift,0.,-drift*0.48);
                let q=p-view.eye;
                let p=view.eye+q-(q/18.+Vec3::splat(0.5)).floor()*18.;
                self.add(view,MOTE,p,0.012+seed*0.039,vec3(0.79,0.91,1.02),snow.sqrt()*0.81,seed*TAU,random.unit(),0.72);
            }
        }
        if rain>0.004{
            let mut random=Dice::new(104);
            let total=(rain*if view.compact{572.}else{1340.})as usize;
            for _ in 0..total{
                let p=vec3(random.unit(),random.unit(),random.unit())*22.+vec3(wind*1.35,-13.8,0.4)*time;
                let q=p-view.eye;
                let p=view.eye+q-(q/22.+Vec3::splat(0.5)).floor()*22.;
                self.add(view,DROP,p,0.19,vec3(0.62,0.728,0.824),rain*0.165,wind*0.083,random.unit(),0.019)
            }
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(&mut self,q:&dyn render::post::Mail,state:&world::State,view:View,t:f32,alpha:f32,wind:f32,rain:f32,snow:f32,enabled:bool){
        self.data.clear();self.dropped=0;self.emitted=0;
        if enabled{
            self.ambient(state,alpha,view,t,wind,rain,snow);
        }
        self.count=self.data.len()as u32;
        if self.count>0{
            self.data.sort_unstable_by_key(|s|{
                let d=view.eye.distance_squared(s.pos.truncate());
                std::cmp::Reverse(d.to_bits())
            });
            q.write_late(&self.buffer,0,bytemuck::cast_slice(&self.data))
        }
    }
}
