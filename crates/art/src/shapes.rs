use super::*;
use bytemuck::{Pod,Zeroable};

// Material classes. Shared with surface.wgsl. Colors are authored in display RGB.
pub const BASE:u8=0;
pub const GROUND:u8=1;
pub const GRASS:u8=2;
pub const LEAF:u8=3;
pub const ROCK:u8=4;
pub const WOOD:u8=5;
pub const METAL:u8=6;
pub const FABRIC:u8=7;
pub const TEAM:u8=8;
pub const FLAG:u8=9;
pub const BADGE:u8=10;
pub const SKIN:u8=11;
pub const HAIR:u8=12;
pub const FUR:u8=13;
pub const EYE:u8=14;
pub const GLOW:u8=15;
pub const SHINGLE:u8=16;
pub const CLIFF:u8=17;
pub const MIST:u8=18;
pub const GLASS:u8=19;
pub const CAPE:u8=20;
pub const SAIL:u8=21;
pub const TUFT:u8=22;
pub const PINE:u8=23;
pub const DECAL:u8=24;
pub const STANDARD:u8=25;
pub const IMPORTED:u8=26;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct Vertex{
 pub pos:[f32;3],
 pub normal:[i8;4],
 pub color:[u8;4],
 pub finish:[u8;4],
 pub uv:[u16;2], pub tag:u32,
}
pub const VERTEX_BYTES:usize=std::mem::size_of::<Vertex>();
#[derive(Clone,Copy,Debug)]
pub struct Surface{
 pub rgb:u32,pub class:u8,pub gloss:u8,pub metal:u8,pub ao:u8,
}
impl From<u32> for Surface{fn from(rgb:u32)->Self{mat(rgb,BASE)}}
pub const fn mat(rgb:u32,class:u8)->Surface{
 let (gloss,metal)=match class{METAL=>(166,215),SKIN=>(83,0),FUR|HAIR=>(104,0),GLASS=>(235,32),EYE=>(196,0),GROUND=>(38,0),LEAF|PINE|GRASS=>(58,0),_=>(50,0)};
 Surface{rgb,class,gloss,metal,ao:255}
}
impl Surface{
 pub fn ao(self,ao:f32)->Self{Self{ao:(ao*255.)as u8,..self}}
 pub fn shade(self,mul:f32)->Self{Self{rgb:shade(self.rgb,mul),..self}}
 pub fn finish(self,rough:f32,metal:f32)->Self{Self{gloss:((1.-rough)*255.)as u8,metal:(metal*255.)as u8,..self}}
}

#[derive(Clone,Debug)]
pub struct Mesh{
 pub verts:Vec<Vertex>,pub indices:Vec<u32>,pub xf:Mat4,pub bone:u8,pub tag:u32,
 pub(crate) normal:Mat3,
}
impl Default for Mesh{fn default()->Self{Self{verts:vec![],indices:vec![],xf:Mat4::IDENTITY,bone:0,tag:0,normal:Mat3::IDENTITY}}}
impl Mesh{
 pub fn clear(&mut self){self.verts.clear();self.indices.clear();}
 pub fn set(&mut self,m:Mat4){self.xf=m;self.normal=Mat3::from_mat4(m).inverse().transpose()}
 pub fn push(&mut self,m:Mat4)->Mat4{let old=self.xf;self.set(old*m);old}
 pub fn bone(&mut self,id:u8)->&mut Self{self.bone=id;self}
 pub fn local(&mut self,m:Mat4,f:impl FnOnce(&mut Self)){let old=self.push(m);f(self);self.set(old)}
 pub fn vert(&mut self,p:Vec3,n:Vec3,c:Surface,uv:Vec2)->u32{
    let pos=self.xf.transform_point3(p);
    let normal=(self.normal*n).normalize_or_zero();
    let key=self.verts.len()as u32;
    self.verts.push(Vertex{
        pos:pos.into(),normal:[(127.*normal.x)as i8,(127.*normal.y)as i8,(127.*normal.z)as i8,0],
        color:[(c.rgb>>16) as u8,(c.rgb>>8)as u8,c.rgb as u8,c.ao],finish:[c.gloss,c.metal,c.class,self.bone],
        uv:[(uv.x*65535.)as u16,(uv.y*65535.)as u16],tag:self.tag
    });key
 }
 pub fn triangle(&mut self,a:Vec3,b:Vec3,c:Vec3,s:impl Into<Surface>){
    let n=(b-a).cross(c-a).normalize_or_zero();let s=s.into();
    let i=self.vert(a,n,s,Vec2::ZERO);self.vert(b,n,s,Vec2::X);self.vert(c,n,s,Vec2::Y);
    self.indices.extend_from_slice(&[i,i+1,i+2])
 }
 pub fn quad(&mut self,a:Vec3,b:Vec3,c:Vec3,d:Vec3,s:impl Into<Surface>){
    self.quad_n([a,b,c,d],(b-a).cross(d-a).normalize_or_zero(),s.into())
 }
 pub fn quad_n(&mut self,p:[Vec3;4],n:Vec3,s:Surface){
    let i=self.vert(p[0],n,s,vec2(0.,1.));self.vert(p[1],n,s,Vec2::ONE);self.vert(p[2],n,s,Vec2::X);self.vert(p[3],n,s,Vec2::ZERO);
    self.face(i,i+1,i+2,i+3)
 }
 pub fn face(&mut self,a:u32,b:u32,c:u32,d:u32){self.indices.extend_from_slice(&[a,b,c,a,c,d])}
 pub fn cuboid(&mut self,center:Vec3,size:Vec3,s:impl Into<Surface>){
    let s=s.into();let t=size*0.5;
    for (x,y,z) in [(Vec3::X,Vec3::Y,Vec3::Z),(Vec3::Z,Vec3::X,Vec3::Y),(Vec3::Y,Vec3::Z,Vec3::X)]{
       for k in [-1.,1.]{
          let a=center+t*z*k;let w=x*t*k;let h=y*t;
          self.quad_n([a-w-h,a+w-h,a+w+h,a-w+h],z*k,s.ao(s.ao as f32/255.*(1.+z.y*k*0.12).min(1.)))
       }
    }
 }
 pub fn slab(&mut self,x:f32,y:f32,z:f32,w:f32,h:f32,d:f32,s:impl Into<Surface>){self.cuboid(vec3(x,y,z),vec3(w,h,d),s)}
 pub fn beam(&mut self,a:Vec3,b:Vec3,w:f32,d:f32,c:impl Into<Surface>){
     let v=b-a;
     if v.length_squared()<1e-10{return}
     let orient=Quat::from_rotation_arc(Vec3::Y,v.normalize());
     let old=self.push(Mat4::from_rotation_translation(orient,(a+b)*0.5));
     self.cuboid(Vec3::ZERO,vec3(w,v.length(),d),c);self.set(old)
 }
 pub fn cylinder(&mut self,p:Vec3,height:f32,r:f32,s:impl Into<Surface>,steps:u32){
    self.frustum(p-Vec3::Y*height*0.5,p+Vec3::Y*height*0.5,r,r,s,steps)
 }
 pub fn frustum(&mut self,a:Vec3,b:Vec3,r0:f32,r1:f32,s:impl Into<Surface>,steps:u32){
    let delta=b-a;
    if delta.length_squared()<1e-9{return}
    let s=s.into();
    let dir=delta.normalize();
    let cross=if dir.y.abs()<0.95{Vec3::Y}else{Vec3::Z};
    let u=dir.cross(cross).normalize();let v=dir.cross(u);
    let n0=self.verts.len()as u32;
    let incline=(r0-r1)/delta.length();
    let start=a;let end=b;
    for j in 0..steps{
      let theta=(j as f32+0.5)*TAU/steps as f32;
      let dir_r=u*theta.cos()+v*theta.sin();
      let n=(dir_r+dir*incline).normalize();
      self.vert(start+dir_r*r0,n,s,vec2(j as f32/steps as f32,1.));
      self.vert(end+dir_r*r1,n,s,vec2(j as f32/steps as f32,0.));
      let i=n0+j*2;let right=n0+(j+1)%steps*2;
      self.face(i,right,right+1,i+1);
      if j>1{
         if r0>0.0001{self.indices.extend_from_slice(&[n0,i,i-2])}
         if r1>0.0001{self.indices.extend_from_slice(&[n0+1,i-1,i+1])}
      }
    }
 }
 /// An indexed lathed surface with rings of (vertical offset, X radius, Z radius, Z offset).
 pub fn rings(&mut self,p:Vec3,profile:&[[f32;4]],s:impl Into<Surface>,steps:u32){
    let s=s.into();let off=self.verts.len()as u32;
    for (k,&[y,xr,zr,z]) in profile.iter().enumerate(){
       let prev=profile[k.saturating_sub(1)];
       let next=profile[(k+1).min(profile.len()-1)];
       for j in 0..steps{
           let t=(j as f32+0.5)*TAU/steps as f32;
           let a=t.cos();let b=t.sin();
           let up=vec3(a*(next[1]-prev[1]),next[0]-prev[0],(next[3]-prev[3])+b*(next[2]-prev[2]));
           let side=vec3(-b*xr.max(0.0001),0.,a*zr.max(0.0001));
           let n=up.cross(side).normalize_or_zero();
           let v=self.vert(p+vec3(a*xr,y,b*zr+z),n,s,vec2(j as f32/steps as f32,1.-k as f32/(profile.len()-1)as f32));
           if k>0{
               let r=off+k as u32*steps+(j+1)%steps;
               self.face(v-steps,v,r,r-steps)
           }
       }
    }
 }
 pub fn oval(&mut self,p:Vec3,r:Vec3,s:impl Into<Surface>,steps:u32,rows:u32){
   let s=s.into();let base=self.verts.len()as u32;
   let inv=Vec3::ONE/r.max(Vec3::splat(0.00001));
   for k in 0..=rows {
     let phi=(k as f32/rows as f32-0.5)*PI;
     let (t,h)=phi.sin_cos();
     for j in 0..steps{
        let (b,a)=(j as f32*TAU/steps as f32).sin_cos();
        let radial=vec3(h*a,t,h*b);let n=(radial*inv).normalize();
        let v=self.vert(p+r*radial,n,s,vec2(j as f32/steps as f32,1.-k as f32/rows as f32));
        if k>0{
          let d=base+steps*k+(j+1)%steps;
          if k!=rows{self.indices.extend_from_slice(&[v-steps,v,d])}
          if k!=1{self.indices.extend_from_slice(&[v-steps,d,d-steps])}
        }
     }
   }
 }
 /// Facets keep a small radial normal component for broad highlights on angular organic shapes.
 pub fn stone(&mut self,p:Vec3,r:Vec3,s:impl Into<Surface>,dice:&mut Dice,steps:u32){
    let s=s.into();let first=self.verts.len()as u32;let turn=dice.f(-0.3,0.3);
    let bottom=self.vert(p-Vec3::Y*r.y,Vec3::NEG_Y,s.ao(0.5),Vec2::ZERO);
    let top=self.vert(p+Vec3::Y*r.y,Vec3::Y,s,Vec2::ONE);
    for k in 0..2 {
      for j in 0..steps{
       let (z,x)=((j as f32+k as f32*0.4)*TAU/steps as f32+turn).sin_cos();
       let f=vec3(x*dice.f(0.79,1.24),-0.44+k as f32*0.96+dice.f(-0.27,0.23),z*dice.f(0.77,1.13));
       let n=(f/r.max(Vec3::splat(0.03))).normalize();
       let i=self.vert(p+r*f,n,s.shade(dice.f(0.85,1.12)).ao(0.78+0.22*k as f32),vec2(j as f32/steps as f32,k as f32));
       let next=first+2+steps*k+(j+1)%steps;
       if k==0{self.indices.extend_from_slice(&[bottom,i,next])}
       else{self.face(i-steps,i,next,next-steps);self.indices.extend_from_slice(&[i,top,next])}
      }
    }
 }
 pub fn join(&mut self,m:&Mesh){
   let start=self.verts.len()as u32;
   self.verts.extend_from_slice(&m.verts);
   self.indices.extend(m.indices.iter().map(|&i|i+start));
 }
 pub fn bounds(&self)->[f32;4]{
    let mut lo=Vec3::splat(f32::MAX);let mut hi=-lo;
    for v in &self.verts{let p=Vec3::from_array(v.pos);lo=lo.min(p);hi=hi.max(p)}
    let c=(lo+hi)*0.5;
    c.extend(self.verts.iter().map(|v|Vec3::from_array(v.pos).distance_squared(c)).fold(0.,f32::max).sqrt()).to_array()
 }
}
