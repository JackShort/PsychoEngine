//! Metre-space height fields. The renderer, navigation bake, lights and agent queries
//! all sample this source. The valley preset is retained for older project files.
use glam::{vec3,Vec3,Vec2};
use serde::{Serialize,Deserialize};
use crate::{Game,valid_color,Result};

pub fn smooth(lo:f32,hi:f32,x:f32)->f32{
 let t=((x-lo)/(hi-lo)).clamp(0.,1.);t*t*(3.-2.*t)
}
fn rand(x:i32,y:i32)->f32{(crate::mix((x as u32).wrapping_mul(381201)^(y as u32).wrapping_mul(47993))>>8)as f32/16777216.}
pub fn noise(x:f32,z:f32)->f32{
 let i=x.floor()as i32;let j=z.floor()as i32;
 let a=smooth(0.,1.,x-i as f32);let b=smooth(0.,1.,z-j as f32);
 let lower=rand(i,j)*(1.-a)+rand(i+1,j)*a;
 let upper=rand(i,j+1)*(1.-a)+rand(i+1,j+1)*a;
 lower*(1.-b)+upper*b
}
// Legacy valley and river geometry also participates in authoritative
// contacts and water queries. Use glam's portable scalar libm path.
fn sin(v:f32)->f32{Vec2::from_angle(v).y}
fn cos(v:f32)->f32{Vec2::from_angle(v).x}
fn radial(x:f32,z:f32)->f32{glam::DVec2::new(f64::from(x),f64::from(z)).length()as f32}
pub fn stream(z:f32)->f32{47.7+2.71*sin(z*0.093)+1.18*cos(z*0.15)}
pub fn channel(x:f32,z:f32)->f32{
 let bridge=1.-smooth(2.3,6.,(z+4.).abs());
 ((x-stream(z)).abs()-1.75-0.8*cos(z*0.22)+bridge*0.54).max(-1.)
}
pub fn height(x:f32,z:f32)->f32{
 let radius=radial(x,z);
 let mild=0.22*sin(x*0.19+z*0.075)+0.17*cos(z*0.27-0.4)+0.31*cos(z*0.103+x*0.06)
               +0.16*cos(x*0.36+z*0.09)+0.15*noise(x*0.4,z*0.4);
 // Skip terms only where their smooth weight is exactly zero. This is
 // also the contact sampler for fixed-tick simulation, independent of LOD.
 let ridge=if radius<=13.{0.}else{1.17*(0.5+0.5*sin(x*0.175+z*0.03+1.))*smooth(13.,37.,radius)};
 let hills=if radius<=52.{0.}else{smooth(52.,109.,radius)*(1.+13.8*noise(x*0.022+4.,z*0.024+5.)+2.74*noise(x*0.058-7.,z*0.061)+1.31*noise(x*0.14,z*0.13))};
 let base=(mild+ridge).max(-0.278)+hills;
 // The river centre deviates by at most 2.71+1.18 m. The full influence
 // extends at most 1.75+0.8+2.4 m beyond it, including the smooth bank.
 if (x-47.7).abs()>=9. || z.abs()>=77.{return base}
 let banks=1.-smooth(-0.8,2.4,channel(x,z));
 base+( -1.77-base)*banks*(1.-smooth(56.,77.,z.abs()))
}
pub fn normal(x:f32,z:f32)->Vec3{
    let h=0.14;vec3(height(x-h,z)-height(x+h,z),h*2.,height(x,z-h)-height(x,z+h)).normalize()
}
pub fn road(x:f32,z:f32)->f32{
    let a=(x*0.81-z*0.69+1.65*sin(z*0.09)-1.).abs();
    let b=(x*0.65+z*0.75+2.15*sin(x*0.074)+0.8).abs();
    let c=(z+4.+1.6*sin(x*0.155)).abs()+(17.-x).max(0.);
    a.min(b).min(c).min((radial(x,z)-4.2).abs()+0.2)
}

#[derive(Clone,Copy,Default,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="camelCase")]
pub enum Landform {#[default] Flat, Hills, Island, Valley, Void}
#[derive(Clone,Copy,Default,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="camelCase")]
pub enum Water {#[default] Dry, Sea, River}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields,rename_all="camelCase",default)]
pub struct Terrain{
    pub form:Landform,
    #[serde(skip_serializing_if="Option::is_none")]
    pub surfaces:Option<crate::ground::Surfaces>,
    pub water:Water,
    pub seed:u32,
    pub elevation:f32,
    pub relief:f32,
    pub wavelength:f32,
    pub center:[f32;2],
    pub radius:[f32;2],
    pub shore:f32,
    pub max_grade:f32,
    pub wade_depth:f32,
    pub turf:String,
    pub beach:String,
    pub trail:String,
    pub water_color:String,
    pub paths:Vec<Trail>,
    pub brushes:Vec<Brush>,
    pub field:Option<HeightField>,
    /// Ground kilometres across, with painted layers and holes.
    #[serde(skip_serializing_if="Option::is_none")]
    pub landscape:Option<crate::landscape::Landscape>,
    /// Derived for a projected cell. Source catalogs retain authored terrain.
    #[serde(skip)] pub cell_patch:Option<Box<crate::levels::window::Patch>>,
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct HeightField{
    /// Samples are signed centimetres, row-major from min X and min Z.
    pub origin:[f32;2],pub spacing:f32,pub columns:usize,pub rows:usize,pub cm:Vec<i16>
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Trail{pub points:Vec<[f32;2]>,pub width:f32}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Brush{
    pub center:[f32;2],pub radius:f32,#[serde(default)] pub core:f32,
    #[serde(default)] pub add:f32,#[serde(default)] pub level:Option<f32>,
}
impl Default for Terrain{
 fn default()->Self{
    Self{form:Landform::Flat,water:Water::Dry,seed:83,elevation:0.,relief:1.65,wavelength:19.,
        center:[0.,0.],radius:[32.,32.],shore:8.,max_grade:0.73,wade_depth:0.12,
        turf:"#789741".into(),beach:"#d8be81".into(),trail:"#b68d5c".into(),water_color:"#197084".into(),
        paths:vec![],brushes:vec![],field:None,surfaces:None,landscape:None,cell_patch:None}
 }
}
/// `Terrain::road` over some of its pieces: 0 on a path's centre, 1 at its edge.
pub fn road_distance(q:Vec2,pieces:&[(Vec2,Vec2,f32)])->f32{
    pieces.iter().map(|(a,b,width)|{
        let d=*b-*a;
        let t=((q-*a).dot(d)/d.length_squared().max(0.0001)).clamp(0.,1.);
        q.distance_squared(*a+d*t)*4./(width*width)
    }).fold(1e6f32,f32::min).sqrt()
}
impl Game{
    pub fn terrain(&self)->&Terrain{
        static LEGACY:std::sync::OnceLock<Terrain>=std::sync::OnceLock::new();
        self.terrain.as_ref().unwrap_or_else(||LEGACY.get_or_init(Terrain::valley))
    }
}
impl Terrain{
 pub fn valley()->Self{
    Self{form:Landform::Valley,water:Water::River,..Default::default()}
 }
 pub fn legacy(&self)->bool{self.form==Landform::Valley}
 /// A void level retains numeric heights for legacy sampling but has no
 /// height-field surface. Bodies, water and separate meshes are independent.
 pub fn has_ground(&self)->bool{self.form!=Landform::Void}
 pub fn validate(&self)->Result<()>{
    if let Some(config)=&self.surfaces{config.validate()?}
    // A landscape spans kilometres, so its shape may too.
    let large=self.landscape.is_some();
    let limit=|small:f32,wide:f32|if large{wide}else{small};
    let point=|v:&[f32;2]|v.iter().all(|p|p.abs()<=limit(512.,crate::landscape::REACH));
    if !(self.elevation.abs()<=limit(40.,2000.)&&(0.0..=limit(32.,2000.)).contains(&self.relief)&&(1.0..=limit(200.,8192.)).contains(&self.wavelength)
        &&point(&self.center)&&self.radius.iter().all(|x|(1.0..=limit(256.,8192.)).contains(x))&&(1.0..=limit(80.,2000.)).contains(&self.shore)
        &&(0.0..=5.).contains(&self.max_grade)&&(0.0..=40.).contains(&self.wade_depth)){
        return Err("Invalid terrain dimensions, grade or wading limit".into())
    }
    if [&self.turf,&self.beach,&self.trail,&self.water_color].iter().any(|v|!valid_color(v)){return Err("Terrain colors use #RRGGBB".into())}
    if self.water==Water::River&&!self.legacy(){return Err("The river belongs to the valley preset. Use sea for water across a height field".into())}
    if self.legacy()&&(!self.paths.is_empty()||!self.brushes.is_empty()||self.field.is_some()||self.elevation!=0.||self.water!=Water::River){
        return Err("Use flat, hills or island to edit elevation, paths and water".into())
    }
    if large&&(self.paths.iter().map(|p|p.points.len()).sum::<usize>()>4096||self.brushes.len()>2048){
        return Err("A landscape takes at most 2048 brushes and 4096 path points".into())
    }
    if !large&&self.paths.iter().map(|p|p.points.len()).sum::<usize>()>256||self.paths.iter().any(|p|p.points.len()<2||!(0.48..=64.).contains(&p.width)||!p.points.iter().all(point)){
        return Err("Paths require at least two points, width 0.48–64 m and at most 256 total points".into())
    }
    if !large&&self.brushes.len()>128||self.brushes.iter().any(|b|!point(&b.center)||!(0.5..=limit(256.,4096.)).contains(&b.radius)||!(0.0..=0.99).contains(&b.core)||!(b.add.abs()<=limit(40.,2000.))||b.level.is_some_and(|y|!(y.abs()<=limit(40.,2000.)))){
        return Err(if large{"Terrain brushes on a landscape: radius 0.5–4096 m, core fraction 0–0.99 and height ±2000 m"}else{"At most 128 terrain brushes, radius 0.5–256 m, core fraction 0–0.99 and height ±40 m"}.into())
    }
    if let Some(f)=&self.field{
        if !self.placed(f,limit(512.,crate::landscape::REACH))||!(0.25..=128.).contains(&f.spacing)||!(2..=513).contains(&f.rows)||!(2..=513).contains(&f.columns)||f.rows*f.columns!=f.cm.len()||!large&&f.cm.iter().any(|cm|!(-8000..=8000).contains(cm)){
            return Err("Expected 2–513 rows and columns of signed centimetres (±8000), spacing 0.25–128 m".into())
        }
    }
    if let Some(l)=&self.landscape{
        l.validate(self)?;
        if !l.layers.is_empty()&&self.surfaces.is_none(){return Err("Painted layers lie on terrain.surfaces.ground. Configure terrain.surfaces first".into())}
    }
    Ok(())
 }
 /// Whether a height field starts where it may: an authored one within
 /// `reach`, the ground of a live region where its cells begin.
 pub(crate) fn placed(&self,f:&HeightField,reach:f32)->bool{
    if let Some(p)=&self.cell_patch{
        f.columns==(p.segments*p.span) as usize+3&&f.rows==f.columns&&p.spacing==f.spacing&&f.origin==[-((f.columns/2)as f32)*f.spacing;2]
    }else{f.origin.iter().all(|x|x.abs()<=reach)}
 }
 /// Call after changing any field of a terrain that may have been sampled.
 pub fn changed(&mut self){if let Some(l)=&mut self.landscape{l.forget()}}
 /// Everything the heights and holes of a landscape follow from.
 pub(crate) fn source(&self)->String{
    let l=self.landscape.as_ref();
    crate::fingerprint(&((&self.form,self.seed,self.elevation,self.relief,self.wavelength,self.center,self.radius,self.shore,&self.brushes,&self.field),
        l.map(|l|(l.center,l.spacing,l.cells,&l.bands,&l.heights,&l.holes)),l.map(|l|(&l.layers,&l.paint))))
 }
 pub fn height(&self,x:f32,z:f32)->f32{
    if let Some(l)=&self.landscape{return l.height(self,x,z)}
    if let (Some(p),Some(field))=(&self.cell_patch,&self.field){return p.height(field,x,z);}
    if self.legacy(){return height(x,z)}
    self.relief_at(x,z,self.brushes.iter()).clamp(-80.,80.)
 }
 /// The shape before a landscape samples it, with the given brushes.
 pub(crate) fn relief_at<'a>(&self,x:f32,z:f32,brushes:impl Iterator<Item=&'a Brush>)->f32{
    let mut y=self.elevation;
    if matches!(self.form,Landform::Hills|Landform::Island){
        let u=x/self.wavelength+(crate::mix(self.seed)&4095)as f32/16.;
        let v=z/self.wavelength+(crate::mix(self.seed^997)&4095)as f32/16.;
        let hills=(noise(u,v)-0.5)*1.22+(noise(u*2.22,v*2.22)-0.5)*0.58+(noise(u*4.171,v*4.171)-0.5)*0.2;
        y+=hills*self.relief;
        if self.form==Landform::Island{
            let a=(x-self.center[0])/self.radius[0];
            let b=(z-self.center[1])/self.radius[1];
            let edge=((a*a+b*b).sqrt()-1.)*self.radius[0].min(self.radius[1]);
            let sea=smooth(-self.shore*0.52,self.shore*0.48,edge+hills*self.shore*0.31);
            y+=sea*(self.elevation-4.-y);
        }
    }
    if let Some(field)=&self.field{
        let u=((x-field.origin[0])/field.spacing).clamp(0.,(field.columns-1)as f32);
        let v=((z-field.origin[1])/field.spacing).clamp(0.,(field.rows-1)as f32);
        let i=(u as usize).min(field.columns-2);let j=(v as usize).min(field.rows-2);
        let (a,b)=(u-i as f32,v-j as f32);
        let row=|k:usize|{let first=field.columns*k+i;field.cm[first]as f32*(1.-a)+field.cm[first+1]as f32*a};
        y+=(row(j)*(1.-b)+row(j+1)*b)*0.01;
    }
    if let Some(l)=&self.landscape{y+=l.lift(x,z)}
    for b in brushes{
        let d=(x-b.center[0]).powi(2)+(z-b.center[1]).powi(2);
        if d>=b.radius*b.radius{continue}
        let k=1.-smooth(b.core*b.radius,b.radius,d.sqrt());
        y+=(b.level.unwrap_or(y)+b.add-y)*k;
    }
    y
 }
 /// Whether a landscape's ground is cut away here.
 pub fn hole(&self,x:f32,z:f32)->bool{self.landscape.as_ref().is_some_and(|l|l.open(self,x,z))}
 /// Whether an authored hole comes within `reach` metres of a point.
 pub fn hole_near(&self,x:f32,z:f32,reach:f32)->bool{self.landscape.as_ref().is_some_and(|l|l.holes.iter().any(|h|h.near(Vec2::new(x,z),reach)))}
 pub fn has_holes(&self)->bool{self.landscape.as_ref().is_some_and(|l|!l.holes.is_empty())}
 /// The height of the ground at a point, where there is any: not in a hole
 /// and not in a level without ground.
 pub fn ground(&self,x:f32,z:f32)->Option<f32>{(self.has_ground()&&!self.hole(x,z)).then(||self.height(x,z))}
 /// Ground with holes is a thin sheet, and rooms lie below it. Whether a thing
 /// belongs there because it is more than `sink` metres under the sheet.
 /// Without holes a thing under the ground has only sunk into it.
 pub fn under(&self,p:Vec3,sink:f32)->bool{self.has_holes()&&p.y+sink<self.height(p.x,p.z)}
 /// The ground that can carry or cover a thing at a point: none in a hole and
 /// none for a thing in the space below.
 pub fn ground_at(&self,p:Vec3,sink:f32)->Option<f32>{if self.under(p,sink){None}else{self.ground(p.x,p.z)}}
 /// What a particle or a point of cloth that comes from `from` meets at `to`:
 /// the height of the ground, or of the ceiling it is to the space below, and
 /// whether it is that ceiling. The ceiling hangs 0.1 m lower, so what rests on
 /// either side is well clear of the other.
 pub fn sheet(&self,from:Vec3,to:Vec3)->Option<(f32,bool)>{
    let h=self.ground(to.x,to.z)?;
    Some(if self.under(from,0.05){(h-0.1,true)}else{(h,false)})
 }
 /// `under` for a camera or a sound, which can also have sunk into a slope. It
 /// is in the space below if the straight line to what it sees or hears gets
 /// there or to a hole without coming up through the ground.
 pub fn under_facing(&self,p:Vec3,at:Vec3)->bool{
    if !self.under(p,0.){return false}
    let steps=(p.distance(at)*8.).ceil().clamp(1.,4096.)as u32;
    for i in 0..=steps{
        let q=p.lerp(at,i as f32/steps as f32);
        if self.hole(q.x,q.z){return true}
        if q.y>=self.height(q.x,q.z){return false}
    }
    true
 }
 /// The ground's height, or minus infinity in a hole.
 pub fn floor(&self,x:f32,z:f32)->f32{if self.hole(x,z){f32::NEG_INFINITY}else{self.height(x,z)}}
 /// Whether an actor may stand on what is painted here.
 pub fn walkable(&self,x:f32,z:f32)->bool{self.landscape.as_ref().is_none_or(|l|l.walkable(x,z))}
 /// Add what a landscape knows of a point to a query's answer.
 pub fn describe(&self,x:f32,z:f32,out:&mut serde_json::Value){
    if let Some(l)=&self.landscape{
        let w=l.weights(x,z);
        out["hole"]=self.hole(x,z).into();
        out["layers"]=l.layers.iter().zip(w).map(|(l,w)|(l.id.clone(),serde_json::json!(w))).collect::<serde_json::Map<_,_>>().into();
    }
 }
 /// Whether the ground lies between two points of a clear line. Without
 /// holes, a point under the ground counts as behind it.
 pub fn between(&self,a:Vec3,b:Vec3,tolerance:f32)->bool{
    if !self.has_holes(){return self.height(b.x,b.z)>b.y+tolerance}
    if self.hole(b.x,b.z){return false}
    let under=|p:Vec3|self.height(p.x,p.z)>p.y+tolerance;
    under(a)!=under(b)
 }
 /// The straight pieces of paths that `road` can put below `reach` inside a
 /// rectangle.
 pub fn trails_near(&self,lo:Vec2,hi:Vec2,reach:f32)->Vec<(Vec2,Vec2,f32)>{
    self.paths.iter().flat_map(|p|p.points.windows(2).map(|v|(Vec2::from_array(v[0]),Vec2::from_array(v[1]),p.width)))
        .filter(|(a,b,w)|(a.min(*b)-*w*0.5*reach).cmple(hi).all()&&(a.max(*b)+*w*0.5*reach).cmpge(lo).all()).collect()
 }
 pub fn normal(&self,x:f32,z:f32)->Vec3{
    if self.legacy(){return normal(x,z)}
    let h=0.25;
    vec3(self.height(x-h,z)-self.height(x+h,z),h*2.,self.height(x,z-h)-self.height(x,z+h)).normalize()
 }
 pub fn position(&self,x:f32,z:f32)->Vec3{vec3(x,self.height(x,z),z)}
 /// 0 on the center line, 1 at the edge of the painted path.
 pub fn road(&self,x:f32,z:f32)->f32{
    if let Some(p)=&self.cell_patch{return p.road(x,z);}
    if self.legacy(){return road(x,z)}
    let q=Vec2::new(x,z);
    let mut d2=1e6f32;
    for path in &self.paths{
       for pair in path.points.windows(2){
           let a=Vec2::from_array(pair[0]);let d=Vec2::from_array(pair[1])-a;
           let t=((q-a).dot(d)/d.length_squared().max(0.0001)).clamp(0.,1.);
           d2=d2.min(q.distance_squared(a+d*t)*4./(path.width*path.width));
       }
    }
    d2.sqrt()
 }
 /// Static footprint for legacy `Terrain.water` (`Dry` / `Sea` / `River`).
 /// Use `plugin::services::static_water_field` when a compiled water plugin is active.
 pub fn water_at(&self,x:f32,z:f32)->bool{
    match self.water{
        Water::Dry=>false,Water::Sea=>true,
        Water::River=>(x-stream(z)).abs()<4.67&&z.abs()<68.
    }
 }
 pub fn bank(&self,x:f32,z:f32,level:f32)->f32{
    match self.water{
        Water::Dry=>1000.,
        Water::River=>channel(x,z),
        Water::Sea=>(self.height(x,z)-level-0.06)*2.8,
    }
 }
}
