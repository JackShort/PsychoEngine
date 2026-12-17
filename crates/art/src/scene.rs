use super::*;
use serde::{Serialize, Deserialize};
use bytemuck::{Pod,Zeroable};
use std::collections::BTreeMap;
use world::Project;

/// A world-space page. A replacement covers the entire previous primitive set.
/// Source positions and semantic IDs are never derived from page ordering.
#[derive(Default)]
pub struct Geometry{
    pub mesh:Mesh,pub clusters:Vec<Cluster>,pub visuals:crate::visual::Stream,
}
#[repr(C)]
#[derive(Clone,Copy,Default,Pod,Zeroable,Debug)]
pub struct Cluster{
    pub sphere:[f32;4],
    pub coarse:[u32;4], // first, count, object, page
    pub fine:[u32;4], // first, count, low 8 flags + near-only index count, pixel threshold
}
impl Cluster{
    /// The ordinary distant range and its shadow stay unchanged. Only a
    /// visible request blocked on its detail page includes this suffix.
    pub fn support_indices(&self)->u32{self.fine[2]>>8}
    pub fn fallback_indices(&self)->u32{self.coarse[1].saturating_add(self.support_indices())}
    fn valid_range(&self,page:u32,indices:u32)->bool{
        let extra=self.support_indices();
        self.coarse[0]%3==0&&self.coarse[1]%3==0&&extra%3==0&&
        (extra==0||page==0&&self.coarse[3]!=0&&self.fine[2]&PARENT!=0&&self.coarse[1]>0)&&
        self.coarse[0].checked_add(self.fallback_indices()).is_some_and(|n|n<=indices)
    }
}
#[repr(C)]
#[derive(Clone,Copy,Default,Pod,Zeroable,Debug,Serialize,Deserialize)]
pub struct BoxProxy{
 pub min:[f32;4],pub max:[f32;4], // min.w = material tag, max.w = glow
 pub albedo:[f32;4],
}
impl BoxProxy{
 pub fn bounds(lo:Vec3,hi:Vec3,color:Vec3,tag:u32,glow:f32)->Self{
    Self{min:lo.extend(tag as f32).to_array(),max:hi.extend(glow).to_array(),albedo:color.extend(0.).to_array()}
 }
 pub fn oriented(m:Mat4,center:Vec3,size:Vec3,rgb:u32,tag:u32,glow:f32)->Self{
    let c=m.transform_point3(center);
    let r=(m.x_axis.truncate().abs()*size.x+m.y_axis.truncate().abs()*size.y+m.z_axis.truncate().abs()*size.z)*0.5;
    Self::bounds(c-r,c+r,linear(rgb),tag,glow)
 }
}
#[repr(C)]
#[derive(Clone,Copy,Default,Pod,Zeroable,Debug,Serialize,Deserialize,PartialEq)]
pub struct Radiance{
 pub pos_radius:[f32;4],
 pub color_watts:[f32;4],
 #[serde(default,skip_serializing_if="no_cone")] pub direction:[f32;4],
 #[serde(default,skip_serializing_if="no_cone")] pub cone:[f32;4],
}
fn no_cone(v:&[f32;4])->bool{*v==[0.;4]}
impl Radiance{
 /// Shared photometry for authored sources and fixed-tick light streams.
 pub fn point(position:Vec3,radius:f32,rgb:Vec3,lumens:f32,scattering:f32)->Self{
    Self{pos_radius:position.extend(radius).to_array(),
        color_watts:rgb.extend(lumens*0.0159).to_array(),
        direction:[0.;4],cone:[0.,scattering,0.,0.]}
 }
 pub fn local(light:&world::Light,m:Mat4)->Self{
    let mut lamp=Self::point(m.w_axis.truncate(),light.radius,linear(to_rgb(&light.color)),light.lumens,light.scattering.unwrap_or(0.));
    if let Some(s)=light.spot.as_ref(){
        let cos_inner=s.inner.to_radians().cos();
        let cos_outer=s.outer.to_radians().cos();
        let axis=m.transform_vector3(Vec3::from_array(s.direction)).normalize_or(Vec3::NEG_Z);
        // Normalize by solid angle with the cosine ramp integrated over
        // the penumbra. Bound small sources in the HDR target.
        lamp.color_watts[3]*= (2./(1.-(cos_outer+cos_inner)*0.5)).min(32.);
        lamp.direction=axis.extend(cos_outer).to_array();
        lamp.cone[0]=cos_inner;
    }
    lamp
 }
}
#[derive(Clone,Debug,Serialize,Deserialize,Default)]
pub struct Prototype{
    pub id:u32,pub name:String,pub role:String,pub scatter:bool,
    pub instances:Vec<Placement>,
}
#[derive(Clone,Copy,Debug,Serialize,Deserialize,Default)]
pub struct Placement{
    pub matrix:[f32;16],pub color:[f32;3],pub tag:u32,pub shadow:bool
}
impl Placement{
    pub fn place(m:Mat4,tint:Vec3,tag:u32,shadow:bool)->Self{
        Self{matrix:m.to_cols_array(),color:tint.to_array(),tag,shadow}
    }
}
#[derive(Debug,Serialize,Deserialize,Default)]
#[serde(rename_all="camelCase")]
pub struct Manifest{
 pub version:u32,pub pages:Vec<Page>,
 #[serde(default,skip_serializing_if="zero")]pub background_width:u32,
 #[serde(default,skip_serializing_if="crate::visual::Catalog::is_empty")]pub visuals:crate::visual::Catalog,
 #[serde(default)]pub prototypes:Vec<Prototype>,
 #[serde(default,skip_serializing_if="Vec::is_empty")]pub prototype_hierarchy:Vec<crate::refinement::Group>,
 #[serde(default)]pub actors:Vec<String>,
 #[serde(default)]pub materials:Vec<crate::material::Layer>,
 pub proxies:Vec<BoxProxy>,pub lights:Vec<Radiance>,
 #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub switches:BTreeMap<usize,String>,
 pub labels:BTreeMap<u32,String>,
}
#[derive(Debug,Serialize,Deserialize,Default)]
#[serde(rename_all="camelCase")]
pub struct Page{
    pub id:u32,pub name:String,pub digest:String,pub vertex_count:u32,pub index_count:u32,
    #[serde(default,skip_serializing_if="zero")]pub visual_vertices:u32,
 #[serde(default,skip_serializing_if="zero")]pub visual_indices:u32,
 pub cluster_count:u32,pub bytes:usize,pub sphere:[f32;4],pub priority:u32,
}

fn zero(n:&u32)->bool{*n==0}
pub const CAST:u32=1;
pub const GRASS_ONLY:u32=2;
pub const BACKDROP:u32=4;
pub const FIXED:u32=8;
pub const PARENT:u32=16;
pub const MOVEMENT:u32=32;
pub const INSTANCE:u32=64;
pub const MAX_VERTICES:usize=2400000;
pub const MAX_INDICES:usize=5400000;
pub const MAX_CLUSTERS:usize=8192;
impl Geometry{
 pub fn add(&mut self,mesh:&Mesh,id:u32,page:u32,flags:u32,threshold:u32){
    if mesh.indices.is_empty(){return}
    let start=self.mesh.indices.len()as u32;
    self.mesh.join(mesh);
    self.clusters.push(Cluster{sphere:mesh.bounds(),coarse:[start,mesh.indices.len()as u32,id,page],
        fine:[0,0,flags,threshold]})
 }
 pub fn absorb(&mut self,src:&Self){
    let offset=self.mesh.indices.len()as u32;
    self.mesh.join(&src.mesh);
    self.clusters.extend(src.clusters.iter().map(|c|{
        let mut out=*c;out.coarse[0]+=offset;out
    }))
 }
 pub fn size(&self)->usize{self.mesh.verts.len()*VERTEX_BYTES+self.mesh.indices.len()*4+self.clusters.len()*std::mem::size_of::<Cluster>()+self.visuals.byte_len()}
 pub fn encode(&self,id:u32,name:&str,priority:u32)->(Page,Vec<u8>){
    let header=[0x41525431,id,self.mesh.verts.len()as u32,self.mesh.indices.len()as u32,self.clusters.len()as u32];
    let mut buf=Vec::with_capacity(20+self.size());
    buf.extend_from_slice(bytemuck::cast_slice(&header));
    buf.extend_from_slice(bytemuck::cast_slice(&self.mesh.verts));
    buf.extend_from_slice(bytemuck::cast_slice(&self.mesh.indices));
    buf.extend_from_slice(bytemuck::cast_slice(&self.clusters));
    self.visuals.write(&mut buf);
    let page=Page{id,name:name.into(),visual_vertices:self.visuals.vertices.len()as u32,visual_indices:self.visuals.indices.len()as u32,digest:world::digest(&buf),vertex_count:header[2],index_count:header[3],cluster_count:header[4],sphere:self.mesh.bounds(),bytes:buf.len(),priority};
    (page,buf)
 }
 pub fn decode(page:&Page,bytes:&[u8])->Result<Self,String>{
    fn list<T:Pod>(input:&mut &[u8],count:u32)->Result<Vec<T>,String>{
        let bytes=(count as usize).checked_mul(std::mem::size_of::<T>()).ok_or("range")?;
        let (data,rest)=input.split_at_checked(bytes).ok_or("truncated")?;
        let mut v=vec![T::zeroed();count as usize];
        bytemuck::cast_slice_mut::<T,u8>(&mut v).copy_from_slice(data);*input=rest;Ok(v)
    }
    if bytes.len()!=page.bytes||world::digest(bytes)!=page.digest{return Err(format!("invalid geometry page {}",page.id))}
    let mut cursor=bytes;
    let header=list::<u32>(&mut cursor,5)?;
    if header!=[0x41525431,page.id,page.vertex_count,page.index_count,page.cluster_count]||header[2]as usize>MAX_VERTICES||header[3]as usize>MAX_INDICES||header[4]as usize>MAX_CLUSTERS{return Err("invalid art header".into())}
    let verts=list::<Vertex>(&mut cursor,header[2])?;
    let indices=list::<u32>(&mut cursor,header[3])?;
    let clusters=list::<Cluster>(&mut cursor,header[4])?;
    let visuals=crate::visual::Stream::read(cursor)?;
    if visuals.vertices.len()!=page.visual_vertices as usize||visuals.indices.len()!=page.visual_indices as usize||indices.iter().any(|i|*i>=header[2])||clusters.iter().any(|c|
        !c.valid_range(page.id,header[3])||c.sphere.iter().any(|v|!v.is_finite()))||
        // A page with optional suffixes is packed in draw order. Check
        // every adjacent range, including later ordinary spans that could
        // otherwise point backwards into another object's suffix.
        (clusters.iter().any(|c|c.support_indices()!=0)&&clusters.windows(2).any(|pair|
            pair[0].coarse[0]+pair[0].fallback_indices()>pair[1].coarse[0])){
        return Err("invalid art ranges".into())
    }
    Ok(Self{mesh:Mesh{verts,indices,..Default::default()},clusters,visuals})
 }
}
pub fn entity_matrix(project:&Project,e:&world::Entity)->Mat4{
    let t=&e.components.transform;
    let mut pos=Vec3::from_array(t.translation);
    if e.parent.is_none(){pos.y+=project.game.terrain().height(pos.x,pos.z)}
    let m=Mat4::from_scale_rotation_translation(Vec3::from_array(t.scale),Quat::from_array(t.rotation).normalize(),pos);
    if let Some(parent)=e.parent.as_ref().and_then(|id|project.by_id(id)){entity_matrix(project,parent)*m}else{m}
}

#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn malformed_emergency_spans_cannot_alias_other_draws(){
    let mut g=Geometry::default();
    let mut m=Mesh::default();
    m.cuboid(Vec3::ZERO,Vec3::ONE,0xabcdef);
    g.add(&m,43,2,CAST|PARENT,30);
    g.add(&m,44,2,CAST|PARENT,30);
    let valid=|g:&Geometry,page:u32|{
        let (header,bytes)=g.encode(page,"coarse",0);
        Geometry::decode(&header,&bytes).is_ok()
    };
    g.clusters[0].coarse[1]=30;
    g.clusters[0].fine[2]|=6<<8;
    assert!(valid(&g,0));
    assert!(!valid(&g,2));
    for flags in [CAST|(6<<8),PARENT|(9<<8),PARENT|(4<<8),PARENT|(u32::MAX<<8)]{
        g.clusters[0].fine[2]=flags;
        assert!(!valid(&g,0));
    }
 }
 #[test]fn packet(){
    assert_eq!(VERTEX_BYTES,32);assert_eq!(std::mem::size_of::<Cluster>(),48);
    let mut g=Geometry::default();let mut m=Mesh::default();m.cuboid(Vec3::ZERO,Vec3::ONE,0xabcdef);
    g.add(&m,43,2,CAST,30);
    let(page,mut bytes)=g.encode(0,"coarse",0);
    let data=Geometry::decode(&page,&bytes).unwrap();assert_eq!(data.mesh.indices.len(),36);
    bytes[23]=1;assert!(Geometry::decode(&page,&bytes).is_err())
 }
}
