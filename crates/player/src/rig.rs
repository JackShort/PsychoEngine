//! Crowd presentation. Pinned placements use the same evaluator as the fixed step.
use art::{*,cast::*,scene::BoxProxy};
use world::{Project,Role,State,Pos};
use bytemuck::{Pod,Zeroable};
use std::ops::Range;
use serde_json::{json,Value};
#[path="cast_contacts.rs"]
mod contacts;

pub const BATCHES:usize=RIG_TYPES*LEVELS;
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
pub struct Skin{
   pub current:[Mat4;JOINTS],
   pub previous:[Mat4;JOINTS],
   pub dye:Vec4,   // RGB multiplier + emblem
   pub data:Vec4,  // tag, phase seed, selected, contest pulse
}
use world::visual::ensemble::solver::{Pose, REST, CLIPS, Motion, wrap, facing, rx, rz, horsemotion,bodymotion,retarget,courser};
fn position(terrain:&world::Terrain,p:Pos)->Vec3{let [x,z]=p.xy();terrain.position(x,z)}
fn anchor(p:Pos,y:f32)->Vec3{vec3(p.0 as f32*0.01,y,p.1 as f32*0.01)}
fn root_at(terrain:&world::Terrain,p:Pos,prev:Pos,t:f32)->Vec3{
    let q=anchor(prev,0.).lerp(anchor(p,0.),t);terrain.position(q.x,q.z)
}
fn wagon(base:Vec3,heading:f32,dist:f32,time:f32)->Pose{
 let mut a=REST;
 a[0]=Mat4::from_translation(base)*rot(heading);
 for k in 0..4{
    a[1+k]=a[0]*tr(if k%2==0{-0.923}else{0.923},0.545,if k>1{0.807}else{-0.807})*rx(dist/0.541)
 }
 a[5]=a[0]*tr(0.,2.245,0.289)*rz(0.374*time+dist*0.57);a
}
fn standard(base:Vec3,heading:f32,time:f32,speed:f32)->Pose{
 let mut a=REST;
 a[0]=Mat4::from_translation(base)*rot(wrap(heading).sin()*0.21-0.25)*rx(0.048*(time*1.6).sin())*rz(0.025*speed);a
}
pub struct Cast {
    history:contacts::History, pub realtime:bool, pub wind:f32,
    human:Option<ensemble::Animation>, horse:Option<ensemble::Animation>,
    motions:Vec<Motion>, previous:Vec<Pose>, pub batches:[Vec<Skin>;BATCHES],
    batch_bounds:[Vec<(Vec3,f32)>;BATCHES],
    pub skins:Vec<Skin>,pub ranges:[Range<u32>;BATCHES],
    skin_bounds:Vec<(Vec3,f32)>,
    pub proxies:Vec<BoxProxy>,pub colors:Vec<Vec4>,
    pub marks:Vec<Value>,pub seat_drift:f32,pub foot_error:f32,pub lod:[u32;3],pub units:[u32;RIG_TYPES],
    pub submitted:u32,
}
#[derive(Clone,Copy)]
pub struct View{
 pub eye:Vec3,pub clip:Mat4,pub px:f32,pub compact:bool
}
impl View{
 pub fn visible(&self,p:Vec3,r:f32)->bool{
    let s=self.clip*p.extend(1.);
    let rx=self.clip.row(0).truncate().length()*r*1.45;
    let ry=self.clip.row(1).truncate().length()*r*1.45;
    s.w> -r&&s.x.abs()<=s.w+rx&&s.y.abs()<=s.w+ry
 }
 /// Exact six-plane frustum test for a world-space AABB expanded by `pad`.
 /// Uses WebGPU near (`z >= 0`) for perspective matrices and symmetric depth
 /// (`w + z >= 0`) for orthographic / scale test matrices where row 3 is constant.
 pub fn visible_box(&self,lo:Vec3,hi:Vec3,pad:f32)->bool{
    let mid=(lo+hi)*0.5;
    let ext=(hi-lo)*0.5+Vec3::splat(pad);
    let p=self.clip*mid.extend(1.);
    let r0=self.clip.row(0).truncate();
    let r1=self.clip.row(1).truncate();
    let r2=self.clip.row(2).truncate();
    let r3=self.clip.row(3).truncate();
    let near=if r3!=Vec3::ZERO{
        p.z>= -(r2.abs().dot(ext))
    }else{
        p.w+p.z>= -((r3+r2).abs().dot(ext))
    };
    p.w+p.x>= -((r3+r0).abs().dot(ext))
        && p.w-p.x>= -((r3-r0).abs().dot(ext))
        && p.w+p.y>= -((r3+r1).abs().dot(ext))
        && p.w-p.y>= -((r3-r1).abs().dot(ext))
        && near
        && p.w-p.z>= -((r3-r2).abs().dot(ext))
 }
 fn tier(&self,p:Vec3)->usize{
    let pixels=self.px/self.eye.distance(p).max(0.1)*if self.compact{0.79}else{1.};
    if pixels>79.{0}else if pixels>29.{1}else{2}
 }
}
/// Every camera that draws one presentation. Scene extraction runs once for
/// all of them: it keeps what any view sees and refines for the view that sees
/// it largest, so one cast, one model list and one set of previous poses serve
/// every view. With a single view each query is that view's own answer.
#[derive(Clone,Copy)]
pub struct Sight<'a>(&'a [View]);
impl<'a> From<&'a View> for Sight<'a>{
 fn from(view:&'a View)->Self{Self(std::slice::from_ref(view))}
}
impl<'a> Sight<'a>{
 /// `views` must not be empty.
 pub fn new(views:&'a [View])->Self{assert!(!views.is_empty());Self(views)}
 pub fn views(&self)->&'a [View]{self.0}
 pub fn first(&self)->&'a View{&self.0[0]}
 pub fn visible(&self,p:Vec3,r:f32)->bool{self.0.iter().any(|v|v.visible(p,r))}
 pub fn visible_box(&self,lo:Vec3,hi:Vec3,pad:f32)->bool{self.0.iter().any(|v|v.visible_box(lo,hi,pad))}
 /// Distance to the closest eye, whether or not that view faces the point.
 pub fn distance(&self,p:Vec3)->f32{self.0.iter().map(|v|v.eye.distance(p)).fold(f32::MAX,f32::min)}
 pub fn distance_squared(&self,p:Vec3)->f32{self.0.iter().map(|v|v.eye.distance_squared(p)).fold(f32::MAX,f32::min)}
 /// The view in which a bounding sphere projects largest. Views that see the
 /// sphere win over views that do not.
 pub fn nearest(&self,p:Vec3,r:f32)->&'a View{
    let mut best=&self.0[0];
    if self.0.len()>1{
        let score=|v:&View|(v.visible(p,r),v.px/v.eye.distance(p).max(0.1));
        let mut top=score(best);
        for v in &self.0[1..]{
            let s=score(v);
            if (s.0&&!top.0)||(s.0==top.0&&s.1>top.1){best=v;top=s}
        }
    }
    best
 }
 fn tier(&self,p:Vec3)->usize{self.0.iter().map(|v|v.tier(p)).min().unwrap()}
}
impl Cast{
 #[cfg(target_arch="wasm32")]
 pub(crate) fn inspection_rig(&self,kind:usize)->Option<&ensemble::Info>{
    match kind{BODY|RIDER=>self.human.as_ref(),HORSE=>self.horse.as_ref(),_=>None}.map(|rig|&rig.info)
 }
 pub fn install(&mut self,body:ensemble::Animation)->Result<(),String>{
    match body.info.kind.as_str(){
        "human" if body.info.names.len()==30&&body.info.clips.len()>=4=>self.human=Some(body),
        "horse" if body.info.names.len()==32&&!body.info.clips.is_empty()=>self.horse=Some(body),
        _=>return Err("unsupported animation rig".into())
    }
    Ok(())
 }
 pub fn new(project:&Project)->Self{
    let counts=project.counts();
    let total=counts.soldiers*2+2*counts.groups+counts.players;
    let mut colors:Vec<Vec4>=project.game.armies.iter().map(|a|{
        let c=linear(to_rgb(&a.color));let e=match a.emblem.as_str(){"sun"=>1.,"river"=>2.,"thorn"=>3.,_=>0.};
        c.extend(e)
    }).collect();
    if let Some(a)=project.scene.entities.iter().find_map(|e|e.components.player.as_ref()){
       colors.push(linear(to_rgb(&a.color)).extend(0.))
    }
    Self{history:contacts::History::new(total),realtime:true,wind:project.game.environment.wind,human:None,horse:None,motions:vec![Motion::default();counts.soldiers+counts.players],previous:vec![REST;total],
        batches:std::array::from_fn(|_|Vec::new()),batch_bounds:std::array::from_fn(|_|Vec::new()),skins:Vec::with_capacity(total),ranges:std::array::from_fn(|_|0..0),skin_bounds:Vec::with_capacity(total),
        proxies:Vec::with_capacity(total),colors,marks:vec![],seat_drift:0.,foot_error:0.,lod:[0;3],units:[0;RIG_TYPES],submitted:0}
 }
 #[allow(clippy::too_many_arguments)]
 fn add(&mut self,slot:usize,kind:usize,tag:u32,owner:usize,pose:&Pose,data:Vec4,tier:usize,reset:bool,bounds:(Vec3,f32)){
    let recent=self.history.publish(slot);
    let reset=reset||self.realtime&&!recent;
    let previous=&mut self.previous[slot];
    let batch=kind*LEVELS+tier;
    self.batches[batch].push(Skin{current:*pose,previous:if reset{*pose}else{*previous},dye:self.colors[owner],data:vec4(tag as f32,data.y,data.z,data.w)});
    self.batch_bounds[batch].push(bounds);
    *previous=*pose;
    self.lod[tier]+=1;self.submitted+=1;
 }
 #[allow(clippy::too_many_arguments)]
 pub fn prepare(&mut self,terrain:&world::Terrain,s:&State,view:Sight<'_>,time:f32,alpha:f32,reset:bool,selection:&[usize],audit:bool){
    self.history.begin(s.tick,alpha,time,reset,self.realtime);
    self.proxies.clear();self.marks.clear();self.lod=[0;3];self.units=[0;RIG_TYPES];self.submitted=0;
    for batch in &mut self.batches{batch.clear()}
    for bounds in &mut self.batch_bounds{bounds.clear()}
    self.seat_drift=0.;self.foot_error=0.;
    let n=s.units.len();
    let actor=s.passive.as_ref().filter(|p|!p.ensemble.is_empty());
    let fixed=|i|actor.and_then(|p|p.ensemble.at(i,alpha)).filter(|v|v.slot.human.is_some()||v.slot.horse.is_some());
    let controls=|target:world::visual::ensemble::Binding|{
        use world::plugins::simulation::key;
        actor.unwrap().joint_layers.blend(target.entity,key(world::visual::ensemble::PART),target.asset,alpha)
    };
    if let Some(w)=&s.walker{
       let drive=fixed(0);
       let p=drive.map_or_else(||root_at(terrain,w.p,w.prev,alpha),|d|d.origin());
       let level=view.tier(p);
       if let Some(d)=drive{self.motions[0]=d.motion}else{
           self.motions[0].track(s,reset,0.37,w.dir,w.walked,(w.p-w.prev).len(),false,false,None);
       }
       let m=self.motions[0];
       let mut body=bodymotion(terrain,p,&m,time,0.37,0.,None);
       if let Some(d)=drive && let Some(binding)=d.slot.human {
           body=d.person(terrain,self.human.as_ref(),controls(binding),None);
       }else if self.history.held(0){body=self.previous[0]}
       else if let Some(rig)=self.human.as_ref(){
           retarget(terrain,rig,&mut body,p,&m,time,0.37,0.,false,self.history.step(0,&self.previous),Default::default())
       }else{
           for k in 0..2{
              let side=k as f32*2.-1.;
              body[3+k]=body[1]*tr(side*0.265,0.422,0.)*rz(0.168*side)*rx(0.08+side*(m.speed*0.18).min(0.78)*(m.cycle*TAU).sin());
              body[5+k]=body[3+k]*tr(0.,-0.28,0.)*rx(-0.28-0.1*m.speed.min(6.));
           }
       }
       self.proxies.push(BoxProxy::bounds(p-vec3(0.24,0.,0.19),p+vec3(0.24,1.93,0.19),self.colors[0].truncate()*0.64,1,0.));
       if audit{self.marks.push(json!({"id":0,"tag":1,"entity":w.id,"tier":level,"pose":CLIPS[m.clip].name,"cycle":m.cycle,"speed":m.speed,"world":p.to_array(),"status":"submitted"}))}
       self.units[BODY]+=1;
       self.add(0,BODY,1,0,&body,vec4(0.,0.37,0.,0.),level,reset,(p+Vec3::Y*1.0,1.6));
    }
    for (i,u) in s.units.iter().enumerate(){
       let g=&s.groups[u.group];
       let owner=g.owner as usize;
       let horse=g.role==Role::Cavalry;
       let kind=if horse{RIDER}else{BODY};
       let seed=(world::mix(i as u32*915+4191)%65536)as f32/65536.;
       let drive=fixed(i);
       let time=drive.map_or(time,|v|v.seconds);
       let p=drive.map_or_else(||root_at(terrain,u.p,u.prev,alpha),|d|d.origin());
       let j=i as u32+1;
       let level=view.tier(p);
       let in_view=view.visible(p+Vec3::Y*1.53,if horse{2.44}else{1.76});
       let alive=u.alive();
       let show=alive||s.tick.saturating_sub(u.out_at)<=36;
       let draw=show&&(in_view||view.distance_squared(p)<8100.);
       let selected=selection.contains(&u.group)as u32 as f32;
       let status=if u.last_hit>0{(1.-s.tick.saturating_sub(u.last_hit)as f32*0.105).max(0.)}else{0.};
       let data=vec4(0.,seed,selected,status);
       if let Some(d)=drive{self.motions[i]=d.motion}else{
           let prior=self.motions[i];
           self.motions[i].sample(i,s,reset,seed);
           self.history.face(i,prior,&mut self.motions[i],horse,facing(u.dir));
       }
       let m=self.motions[i];
       self.units[kind]+=1;
       if horse{self.units[HORSE]+=1}
       if audit{
          self.marks.push(json!({"id":i,"tag":j,"formation":u.group,"entity":g.member_id(i),"tier":level,"mount":horse.then_some(10000+j),
              "pose":CLIPS[m.clip].name,"speed":m.speed,"cycle":m.cycle,"heading":m.heading,
              "world":p.to_array(),"supportNormal":terrain.normal(p.x,p.z).to_array(),
              "status":if !alive{"out"}else if in_view{"submitted"}else{"frustum"}}))
       }
       if alive {
           let h=if horse{2.37}else{1.73};let width=if horse{0.889}else{0.551};
           let half=vec3(width*0.5,0.5*h,width*0.5);
           self.proxies.push(BoxProxy::bounds(p-half+Vec3::Y*half.y,p+half+Vec3::Y*half.y,self.colors[owner].truncate()*0.64+Vec3::splat(0.058),j,0.))
       }
       if !draw{continue}
       // A camera-only zoom can change mesh tier while the pose is held.
       // Re-solving IK on an already corrected palette can move a planted
       // heel. Reuse both partners only when both clocks are identical.
       let held=drive.is_none()&&alive&&self.history.held(i)&&(!horse||self.history.held(n+i));
       let steed=horse.then(||{
          if let Some(d)=drive && let Some(binding)=d.slot.horse {
              return d.mount(terrain,self.horse.as_ref(),controls(binding))
          }
          if held{return self.previous[n+i]}
          let mut palette=horsemotion(terrain,p,&m,time,seed);
          if let Some(profile)=self.horse.as_ref(){courser(terrain,profile,&mut palette,p,&m,time,seed,self.history.step(n+i,&self.previous),self.realtime,Default::default())}
          palette
       });
       let gesture=if u.gesture>0{(s.tick.saturating_sub(u.gesture)as f32*0.102).min(PI).sin()}else{0.};
       let mut body=if let Some(d)=drive && let Some(binding)=d.slot.human {
          d.person(terrain,self.human.as_ref(),controls(binding),steed.as_ref())
       }else if held{self.previous[i]}else{
          let mut pose=bodymotion(terrain,p,&m,time,seed,gesture,steed.as_ref());
          if let Some(rig)=self.human.as_ref(){retarget(terrain,rig,&mut pose,p,&m,time,seed,gesture,horse,self.history.step(i,&self.previous),Default::default())}
          pose
       };
       let retirement=if let Some(d)=drive {d.retirement()}else if alive{Mat4::IDENTITY}else{
          let f=landscape::smooth(0.,36.,s.tick.saturating_sub(u.out_at)as f32);
          Mat4::from_translation(p)*Mat4::from_scale(Vec3::splat(1.-f*0.999))*Mat4::from_translation(-p)
       };
       // The two hem joints are separate from the contact joints. Recompute
       // even for a held pose: a weather edit may keep both clocks fixed.
       let bend=if horse{0.432+0.121*landscape::smooth(0.,5.6,m.speed)}else{0.046+0.299*landscape::smooth(0.,2.8,m.speed)};
       let drive=cloth::Drive{seconds:time,seed,cycle:m.cycle,speed:m.speed,heading:m.heading,wind:self.wind,bend};
       let back=drive.panels(body[cloth::BACK as usize],false);
       body[cloth::BACK_DRIVERS..cloth::BACK_DRIVERS+2].copy_from_slice(&back);
       if let Some(mut mount)=steed{
          let seat=mount[0].transform_point3(SADDLE);
          if self.horse.is_some(){
              let sides=drive.panels(mount[0],true);
              mount[cloth::SIDE_DRIVERS..cloth::SIDE_DRIVERS+2].copy_from_slice(&sides);
              let hand=self.human.as_ref().map_or(body[14].w_axis.truncate(),|h|body[30].transform_point3(h.rest(14)));
              for (side,k) in [(1.,4),(-1.,7)]{
                  let mouth=mount[23].transform_point3(vec3(side*0.097,1.665,1.131));
                  let points=[mouth,mount[0].transform_point3(vec3(side*0.243,0.402,0.848)),mount[0].transform_point3(vec3(side*0.274,0.507,0.508)),hand];
                  for j in 0..3{
                      let dir=points[j+1]-points[j];
                      mount[k+j]=Mat4::from_scale_rotation_translation(vec3(1.,dir.length(),1.),Quat::from_rotation_arc(Vec3::Y,dir.normalize_or(Vec3::Y)),points[j]);
                  }
              }
          }
          let hip=self.human.as_ref().map_or(body[0].w_axis.truncate(),|rig|body[16].transform_point3(rig.rest(0)));
          self.seat_drift=self.seat_drift.max(seat.distance(hip));
          if !alive{for x in &mut mount{*x=retirement* *x}}
          self.add(n+i,HORSE,10000+j,owner,&mount,data,level,reset,(p+Vec3::Y*1.3,2.5))
       }
       if audit&&alive{
          if let Some(foot)=steed.as_ref(){
             for a in &foot[12..16]{let v=a.w_axis.truncate();self.foot_error=self.foot_error.max(terrain.height(v.x,v.z)+0.11-v.y)}
          }else{
             for a in &body[11..13]{let v=a.w_axis.truncate();self.foot_error=self.foot_error.max(terrain.height(v.x,v.z)+0.109-v.y)}
          }
       }
       if !alive{for x in &mut body{*x=retirement* *x}}
       self.add(i,kind,j,owner,&body,data,level,reset,(p+Vec3::Y*1.2,if horse{2.5}else{1.8}))
    }
    for (i,g) in s.groups.iter().enumerate(){
       if g.role==Role::Siege{self.units[ENGINE]+=1}
       if let Some((at,dir,tick))=g.abandoned{
          let origin=position(terrain,at);
          let model=wagon(origin,facing(dir),0.,tick as f32/60.);
          self.add(n*2+i,ENGINE,30000+i as u32,g.owner as usize,&model,vec4(0.,i as f32*0.052,0.,0.),view.tier(origin),reset,(origin+Vec3::Y*1.2,2.8));
          self.proxies.push(BoxProxy::bounds(origin-vec3(0.88,0.,0.98),origin+vec3(0.88,1.98,0.98),linear(0x794631),30000+i as u32,0.));
       }
       self.units[GUIDON]+=1;
       if g.active==0{continue}
       let a=position(terrain,g.center);
       let tier=view.tier(a);
       let side=g.owner as usize;
       let selected=selection.contains(&i)as u32 as f32;
       let data=vec4(0.,i as f32*0.052,selected,0.);
       let carrier=g.indices().filter(|&i|s.units[i].alive()).min_by_key(|&i|(s.units[i].p-g.center).len2()).unwrap_or(g.first);
       if g.role==Role::Siege&&g.abandoned.is_none(){
          let vehicle=wagon(a,facing(g.dir),s.units[carrier].walked as f32*0.01,time);
          self.add(n*2+i,ENGINE,30000+i as u32,side,&vehicle,data,tier,reset,(a+Vec3::Y*1.2,2.8));
          self.proxies.push(BoxProxy::bounds(a-vec3(0.88,0.,0.98),a+vec3(0.88,1.98,0.98),linear(0x794631),30000+i as u32,0.))
       }
       let mut pos=a;
       if g.role==Role::Cavalry{pos.y+=0.914}
       if g.role==Role::Siege{pos.y+=0.45}
       let flag=standard(pos,facing(g.dir),time,self.motions[carrier].speed);
       self.add(n*2+s.groups.len()+i,GUIDON,40000+i as u32,side,&flag,data,tier,reset,(pos+Vec3::Y*1.8,3.2));
    }
    self.skins.clear();
    self.skin_bounds.clear();
    for (k,batch) in self.batches.iter().enumerate(){
       let from=self.skins.len()as u32;self.skins.extend_from_slice(batch);
       self.skin_bounds.extend_from_slice(&self.batch_bounds[k]);
       self.ranges[k]=from..self.skins.len()as u32;
    }
 }
 /// Per-cascade dynamic actor fingerprint for sun shadow caching.
 /// Returns `(hashes, counts, has_actors)` across all sun cascades.
 pub fn cascade_state(
    &self,
    frustums:&[crate::cascades::Frustum;crate::cascades::CASCADES],
    wind:f32,
    seconds:f32,
 ) -> ([u64;crate::cascades::CASCADES],[u32;crate::cascades::CASCADES],[bool;crate::cascades::CASCADES]) {
    let mut hashes=[0u64;crate::cascades::CASCADES];
    let mut counts=[0u32;crate::cascades::CASCADES];
    let mut active=[false;crate::cascades::CASCADES];
    if self.skins.is_empty(){return (hashes,counts,active)}
    use std::hash::Hasher;
    for (batch_idx,range) in self.ranges.iter().enumerate(){
       for idx in range.start as usize..range.end as usize{
          let (center,radius)=self.skin_bounds[idx];
          let mut pose_hash=0u64;
          for (k,frustum) in frustums.iter().enumerate(){
             if !frustum.intersects_sphere(center,radius){continue}
             if pose_hash==0{
                let mut h=std::collections::hash_map::DefaultHasher::new();
                h.write_usize(batch_idx);
                h.write(bytemuck::cast_slice(&self.skins[idx].current));
                if wind!=0.{
                   h.write_u32(wind.to_bits());
                   h.write_u32(seconds.to_bits());
                }
                pose_hash=h.finish().max(1);
             }
             hashes[k]=hashes[k].wrapping_mul(0x100000001b3)^pose_hash;
             counts[k]+=1;
             active[k]=true;
          }
       }
    }
    (hashes,counts,active)
 }
 pub fn report(&self)->Value{
    json!({"soldiers":self.units[BODY]+self.units[RIDER],"mounts":self.units[HORSE],"vehicles":self.units[ENGINE],
      "humanRig":self.human.as_ref().map(|a|&a.info.names),"horseRig":self.horse.as_ref().map(|a|&a.info.names),
      "banners":self.units[GUIDON],"tiers":self.lod,"submitted":self.submitted,"seatDriftM":self.seat_drift,"penetrationM":self.foot_error,"actors":self.marks})
 }
}

#[cfg(test)] mod tests{
 use super::*;
 #[test]fn rig(){
    let p=world::fixtures::example();
    let mut run=world::Run::new(&p,&world::cook_rules(&p.scripts["orders"]).unwrap(),41,255).unwrap();
    let mut actors=Cast::new(&p);
    let mut tiers=[0;3];
    for frame in 0..200{
      let t=frame as f32/200.;let eye=vec3(-10.,1.59+50.*(t*TAU).cos().abs(),30.);
      let view=View{eye,clip:Mat4::perspective_rh(0.85,1.78,0.08,350.)*Mat4::look_at_rh(eye,Vec3::ZERO,Vec3::Y),px:760.,compact:false};
      actors.prepare(p.game.terrain(),&run.state,(&view).into(),t*10.,0.8,frame==0,&[],true);
      assert_eq!(actors.units,[160,40,40,8,24]);
      assert!(actors.seat_drift<0.001&&actors.foot_error<0.002);
      for (k,count) in tiers.iter_mut().enumerate(){*count+=actors.lod[k]}
      assert!(actors.skins.iter().all(|skin|skin.current.iter().all(|bone|bone.is_finite())));
      run.advance(3).unwrap();
    }
    assert!(tiers.iter().all(|n|*n>0));println!("tier samples {tiers:?}")
 }
 #[test]fn sight_keeps_what_any_view_sees_and_refines_for_the_largest(){
    let look=|eye:Vec3,to:Vec3,px:f32|View{eye,clip:Mat4::perspective_rh(0.85,1.78,0.08,350.)*Mat4::look_at_rh(eye,to,Vec3::Y),px,compact:false};
    let west=look(vec3(-40.,2.,0.),vec3(-80.,2.,0.),760.);
    let east=look(vec3(40.,2.,0.),vec3(80.,2.,0.),760.);
    let p=vec3(60.,2.,0.);
    // One view answers for itself, bit for bit.
    let alone=Sight::from(&west);
    assert!(std::ptr::eq(alone.nearest(p,1.),&west));
    assert_eq!(alone.visible(p,1.),west.visible(p,1.));
    assert_eq!(alone.distance(p).to_bits(),west.eye.distance(p).to_bits());
    assert_eq!(alone.distance_squared(p).to_bits(),west.eye.distance_squared(p).to_bits());
    assert_eq!(alone.tier(p),west.tier(p));
    let views=[west,east];
    let both=Sight::new(&views);
    assert!(!west.visible(p,1.)&&east.visible(p,1.)&&both.visible(p,1.));
    assert!(std::ptr::eq(both.nearest(p,1.),&views[1]));
    assert_eq!(both.distance(p),20.);
    assert_eq!(both.tier(p),east.tier(p));
    // A view that faces the point wins over a closer one that looks away.
    let behind=vec3(-30.,2.,0.);
    let facing=look(vec3(60.,2.,0.),behind,760.);
    let pair=[west,facing];
    assert!(!west.visible(behind,1.)&&facing.visible(behind,1.));
    assert!(std::ptr::eq(Sight::new(&pair).nearest(behind,1.),&pair[1]));
    assert_eq!(Sight::new(&pair).distance(behind),10.);
    // Seen by neither, the larger projection decides.
    let hidden=vec3(0.,2.,300.);
    let sharp=View{px:2000.,..west};
    let two=[east,sharp];
    assert!(!Sight::new(&two).visible(hidden,1.));
    assert!(std::ptr::eq(Sight::new(&two).nearest(hidden,1.),&two[1]));
 }
 #[test]fn visible_box_culls_ground_beneath_upward_sky_camera(){
    let eye=vec3(15.,2.,15.);
    // Look straight up at empty sky (up vector along -Z).
    let sky=View{
        eye,
        clip:Mat4::perspective_rh(0.85,1.78,0.1,350.)*Mat4::look_at_rh(eye,eye+Vec3::Y*100.,Vec3::NEG_Z),
        px:760.,
        compact:false,
    };
    // Flat ground chunk directly below the camera is behind the near plane,
    // even though its bounding sphere would overlap the eye.
    assert!(!sky.visible_box(vec3(-10.,-0.5,-10.),vec3(40.,0.25,40.),0.));
    // A tall roof directly above the camera remains visible.
    assert!(sky.visible_box(vec3(10.,12.,10.),vec3(20.,18.,20.),0.));
    // A chunk off to the side at ground height is outside the upward frustum.
    assert!(!sky.visible_box(vec3(60.,0.,60.),vec3(85.,10.,85.),0.));
 }
}
// The interactive player estimates stride at presentation time. A film instead
// steps this same solver once at each authoritative tick, independent of camera
// count, shutter samples, seeking and GPU speed. Store only compact clip state.
pub(super) struct FilmPose(Vec<Motion>);
impl Cast {
    pub(super) fn film_key(&mut self,state:&State)->FilmPose{
        if let Some(w)=&state.walker{
            self.motions[0].track(state,state.tick==0,0.37,w.dir,w.walked,(w.p-w.prev).len(),false,false,None);
        }
        for (i,m) in self.motions.iter_mut().take(state.units.len()).enumerate(){
            let seed=(world::mix(i as u32*915+4191)%65536)as f32/65536.;
            m.sample(i,state,state.tick==0,seed);
        }
        FilmPose(self.motions.clone())
    }
    pub(super) fn film_pose(&mut self,old:&FilmPose,key:&FilmPose,t:f32){
        for ((dst,a),b) in self.motions.iter_mut().zip(&old.0).zip(&key.0){
            *dst=*b;
            dst.cycle=(a.cycle+((b.cycle-a.cycle+0.5).rem_euclid(1.)-0.5)*t).rem_euclid(1.);
            dst.heading=a.heading+wrap(b.heading-a.heading)*t;
            dst.speed=a.speed+(b.speed-a.speed)*t;
            dst.guard=a.guard+(b.guard-a.guard)*t;
        }
    }
}
impl FilmPose{
    pub(super) fn bytes(&self)->usize{self.0.len()*std::mem::size_of::<Motion>()}
}
