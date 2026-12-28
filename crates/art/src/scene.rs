use super::*;
use serde::{Serialize, Deserialize};
use bytemuck::{Pod,Zeroable};
use std::collections::BTreeMap;
use world::Project;

pub mod foundation;
mod gas;
pub use gas::{GasClip, MAX_GAS_BYTES, MAX_GAS_CLIP_BYTES};
/// The first word of a page.
const MAGIC:u32=0x41525431;

/// Boxes a level may give to bounce light.
pub const MAX_PROXIES:usize=262_144;

/// A world-space page. A replacement covers the entire previous primitive set.
/// Source positions and semantic IDs are never derived from page ordering.
#[derive(Default)]
pub struct Geometry{
    pub mesh:Mesh,pub clusters:Vec<Cluster>,pub visuals:crate::visual::Stream,
    /// One packed volume per referenced asset, on page zero only.
    pub gas:BTreeMap<String,Vec<u8>>,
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
 /// Mark a box that only surrounds a rigged surface. The space in it may be
 /// open, so a probe there stays and sees out of it. The red turns negative
 /// and gains a whole number for the source, the same in every box of a model.
 pub fn envelope(mut self,tag:u32)->Self{
    self.albedo[0]=-((1+tag%1023)as f32+self.albedo[0].clamp(0.,0.999));self
 }
 /// Mark a box of thin leaves, which light also reaches from behind. Its green is negative.
 pub fn leaves(mut self)->Self{self.albedo[1]=-self.albedo[1].max(1e-4);self}
 /// Mark a solid box that stands for the ground. A probe that sees it from below is buried.
 pub fn ground(mut self)->Self{self.albedo[3]=Self::GROUND;self}
 pub const GROUND:f32=1.;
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
    if let Some(source)=&light.source{lamp.shape(source,m)}
    lamp
 }
 /// Pack the emitter into fields a point light leaves at zero. `cone[2]`
 /// holds eight times the kind plus, for a rectangle, the angle of its
 /// width axis about the normal in `basis`. Area lights have no cone, so
 /// `direction` holds the rectangle's normal or the tube's axis and
 /// `direction[3]` the half width or half length. `cone[3]` holds the half
 /// height, the tube radius or the sphere radius. Hosts that know nothing
 /// of shapes, the plugin ABI among them, see a point at the centre.
 fn shape(&mut self,source:&world::illumination::Source,m:Mat4){
    use world::illumination::Source;
    let x=m.transform_vector3(Vec3::X).normalize_or(Vec3::X);
    match *source{
        Source::Sphere{radius}=>{self.cone[2]=8.*SHAPE_SPHERE as f32;self.cone[3]=radius;}
        Source::Rect{width,height}=>{
            let normal=m.transform_vector3(Vec3::NEG_Z).normalize_or(Vec3::NEG_Z);
            let (b1,b2)=basis(normal);
            let tangent=(x-normal*x.dot(normal)).normalize_or(b1);
            let angle=tangent.dot(b2).atan2(tangent.dot(b1)).rem_euclid(std::f32::consts::TAU);
            self.direction=normal.extend(0.5*width).to_array();
            self.cone=[0.,self.cone[1],8.*SHAPE_RECT as f32+angle.min(6.2831),0.5*height];
        }
        Source::Tube{length,radius}=>{
            self.direction=x.extend(0.5*length).to_array();
            self.cone=[0.,self.cone[1],8.*SHAPE_TUBE as f32,radius];
        }
    }
 }
 /// Kind of emitter: 0 point, then the `SHAPE_` constants.
 pub fn shape_kind(&self)->u32{(self.cone[2]*0.125).floor().max(0.) as u32&7}
 /// Give a spot light profile `layer`, photometric or projected, turned
 /// `roll` degrees about the beam from the transform's local X towards
 /// cross(X, beam): counterclockwise seen from above for a downlight. Packs above
 /// the shape: `cone[2]` = 64 × (2 × layer + projected + 1) + 8 × kind +
 /// the frame's angle about the beam in `basis`, which the shaders and the
 /// plugin ABI's shape readers leave alone. The power stays the plain
 /// spot's: sources.wgsl trades the cone's normalization for the
 /// profile's gain from the local shadow book.
 pub fn profile(&mut self,m:Mat4,layer:u32,projected:bool,roll:f32){
    if self.cone[0]<=0.||layer>=world::light_profile::MAX_PROFILES as u32{return}
    let axis=Vec3::from_slice(&self.direction[..3]);
    let (b1,b2)=basis(axis);
    let x=m.transform_vector3(Vec3::X).normalize_or(b1);
    let tangent=(x-axis*x.dot(axis)).normalize_or(b1);
    // A positive roll turns C0 towards C90: from the frame's first axis
    // towards its second, cross(x, axis), as sources.wgsl builds them.
    let angle=(tangent.dot(b2).atan2(tangent.dot(b1))-roll.to_radians()).rem_euclid(std::f32::consts::TAU);
    let code=2*layer+projected as u32+1;
    self.cone[2]=64.*code as f32+8.*self.shape_kind() as f32+angle.min(6.2831);
 }
 /// The profile `profile` packed: layer, projected, angle about the beam.
 pub fn profile_code(&self)->Option<(u32,bool,f32)>{
    let k=(self.cone[2]*0.125).floor().max(0.) as u32;
    let code=k>>3;
    (code>0).then(||((code-1)/2,(code-1)%2==1,self.cone[2]-8.*k as f32))
 }
}
pub const SHAPE_RECT:u32=1;
pub const SHAPE_TUBE:u32=2;
pub const SHAPE_SPHERE:u32=3;
/// Orthonormal pair around a unit normal (Duff et al. 2017). area.wgsl
/// builds the same pair to unpack a rectangle's axes.
pub fn basis(n:Vec3)->(Vec3,Vec3){
    let sign=if n.z>=0.{1.}else{-1.};
    let a=-1./(sign+n.z);
    let b=n.x*n.y*a;
    (vec3(1.+sign*n.x*n.x*a,sign*b,-sign*n.x),vec3(b,sign+n.y*n.y*a,-n.y))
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
 /// Prototypes that asked for clusters and did not get them, and why.
 #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub unclustered:BTreeMap<String,String>,
 #[serde(default)]pub materials:Vec<crate::material::Layer>,
 pub proxies:Vec<BoxProxy>,pub lights:Vec<Radiance>,
 pub labels:BTreeMap<u32,String>,
 /// Shapes of the traced triangle trees. Older packages have none and
 /// the player builds them at load.
 #[serde(default,skip_serializing_if="crate::trace::Cooked::is_empty")]pub traced:crate::trace::Cooked,
}
impl Manifest{
    /// The names of all pages, each once. Two pages with the same contents have one name.
    pub fn page_names(&self)->Vec<&str>{
        let mut seen=std::collections::BTreeSet::new();
        self.pages.iter().flat_map(|page|std::iter::once(&page.name).chain(page.parts.iter().map(|part|&part.name)))
            .map(|name|name.as_str()).filter(|name|seen.insert(*name)).collect()
    }
    /// The names of the files that `Geometry::decode_for` takes for the first page, in their order.
    pub fn foundation(&self)->impl Iterator<Item=&str>{
        self.pages.first().into_iter().flat_map(|page|std::iter::once(page.name.as_str()).chain(page.parts.iter().map(|part|part.name.as_str())))
    }
    /// The other files of the foundation that a `scenery.json` lists.
    pub fn parts(scenery:&[u8])->Option<Vec<foundation::Part>>{
        #[derive(Deserialize,Default)]struct Row{#[serde(default)]parts:Vec<foundation::Part>}
        #[derive(Deserialize)]struct Rows{#[serde(default)]pages:Vec<Row>}
        Some(serde_json::from_slice::<Rows>(scenery).ok()?.pages.into_iter().next().unwrap_or_default().parts)
    }
    /// Number and digest of every page that a `scenery.json` lists.
    pub fn listed(scenery:&[u8])->Option<Vec<(u32,String)>>{
        #[derive(Deserialize)]struct Row{id:u32,digest:String}
        #[derive(Deserialize)]struct Rows{#[serde(default)]pages:Vec<Row>}
        Some(serde_json::from_slice::<Rows>(scenery).ok()?.pages.into_iter().map(|p|(p.id,p.digest)).collect())
    }
}
#[derive(Clone,Debug,Serialize,Deserialize,Default)]
#[serde(rename_all="camelCase")]
pub struct Page{
    pub id:u32,pub name:String,pub digest:String,pub vertex_count:u32,pub index_count:u32,
    #[serde(default,skip_serializing_if="zero")]pub visual_vertices:u32,
 #[serde(default,skip_serializing_if="zero")]pub visual_indices:u32,
 /// Blocks of packed vertices, see `visual::pack`. Zero in a build that was made before they were packed.
 #[serde(default,skip_serializing_if="zero")]pub visual_blocks:u32,
 pub cluster_count:u32,pub bytes:usize,pub sphere:[f32;4],pub priority:u32,
 /// The other files of the foundation, in the order of their names. What is said of its models
 /// counts them, while the digest and the bytes are those of `foundation.mesh`.
 #[serde(default,skip_serializing_if="Vec::is_empty")]pub parts:Vec<foundation::Part>,
 /// The trailing clips of this file, in asset ID order, before any parts.
 #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub gas:BTreeMap<String,GasClip>,
}

impl Page{
    /// A page whose name says what is in it. Two pages with the same contents
    /// share one file, and `scenery.json` tells which numbers stand for it.
    pub fn by_contents(mut self)->Self{self.name=self.digest[..32].into();self}
    /// Bytes of all its files.
    pub fn size(&self)->usize{self.bytes+self.parts.iter().map(|part|part.bytes).sum::<usize>()}
    /// What `Geometry::decode_for` takes. `file` reads one by its name, without folder and ending.
    pub fn read<E>(&self,mut file:impl FnMut(&str)->Result<Vec<u8>,E>)->Result<Vec<u8>,E>{
        let mut out=file(&self.name)?;
        for part in &self.parts{out.append(&mut file(&part.name)?)}
        Ok(out)
    }
    /// Blocks of vertices and words of indices that its models need on the
    /// graphics card. `clustered` for a page of the hierarchy.
    pub fn room(&self,clustered:bool)->[u32;2]{
        use crate::visual::pack;
        let (vertices,indices)=(self.visual_vertices as usize,self.visual_indices as usize);
        let blocks=if self.visual_blocks>0{self.visual_blocks as usize}else if clustered{pack::most_page_blocks(indices)}else{pack::most_blocks(vertices)};
        [blocks as u32,if clustered{pack::page_words(indices/3)}else{indices}as u32]
    }
}
fn zero(n:&u32)->bool{*n==0}
pub const CAST:u32=1;
pub const GRASS_ONLY:u32=2;
pub const BACKDROP:u32=4;
pub const FIXED:u32=8;
pub const PARENT:u32=16;
pub const MOVEMENT:u32=32;
pub const INSTANCE:u32=64;
pub const MAX_VERTICES:usize=world::budgets::DEFAULT_GEOMETRY_VERTICES;
pub const MAX_INDICES:usize=world::budgets::DEFAULT_GEOMETRY_INDICES;
pub const MAX_CONFIGURED_VERTICES:usize=world::budgets::MAX_GEOMETRY_VERTICES;
pub const MAX_CONFIGURED_INDICES:usize=world::budgets::MAX_GEOMETRY_INDICES;
pub const MAX_CLUSTERS:usize=usize::MAX/2;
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
 pub fn size(&self)->usize{self.mesh.verts.len()*VERTEX_BYTES+self.mesh.indices.len()*4+self.clusters.len()*std::mem::size_of::<Cluster>()+self.visuals.byte_len()+self.gas.values().map(Vec::len).sum::<usize>()}
 /// The number of the page is only in the list. In the file it would change with
 /// every page more or less in the models before it, and the file with it.
 pub fn encode(&self,id:u32,name:&str,priority:u32)->(Page,Vec<u8>){
    let header=[MAGIC,0,self.mesh.verts.len()as u32,self.mesh.indices.len()as u32,self.clusters.len()as u32];
    let mut buf=Vec::with_capacity(20+self.size());
    buf.extend_from_slice(bytemuck::cast_slice(&header));
    buf.extend_from_slice(bytemuck::cast_slice(&self.mesh.verts));
    buf.extend_from_slice(bytemuck::cast_slice(&self.mesh.indices));
    buf.extend_from_slice(bytemuck::cast_slice(&self.clusters));
    self.visuals.write(&mut buf);
    let gas=self.write_gas(&mut buf);
    let page=Page{id,name:name.into(),visual_vertices:self.visuals.vertices.len()as u32,visual_indices:self.visuals.indices.len()as u32,visual_blocks:self.visuals.blocks()as u32,digest:world::digest(&buf),vertex_count:header[2],index_count:header[3],cluster_count:header[4],sphere:self.mesh.bounds(),bytes:buf.len(),priority,parts:vec![],gas};
    (page,buf)
 }
 pub fn decode(page:&Page,bytes:&[u8])->Result<Self,String>{
    Self::decode_for(page,bytes,false)
 }
 /// `bytes` is the file of the page. For the foundation the files of its parts come after it.
 /// Given away, they are let go before the vertices take their room.
 pub fn decode_for<'a>(page:&Page,bytes:impl Into<std::borrow::Cow<'a,[u8]>>,native:bool)->Result<Self,String>{
    let all=bytes.into();
    let bytes=&*all;
    fn list<T:Pod>(input:&mut &[u8],count:u32)->Result<Vec<T>,String>{
        let bytes=(count as usize).checked_mul(std::mem::size_of::<T>()).ok_or("range")?;
        let (data,rest)=input.split_at_checked(bytes).ok_or("truncated")?;
        let mut v=vec![T::zeroed();count as usize];
        bytemuck::cast_slice_mut::<T,u8>(&mut v).copy_from_slice(data);*input=rest;Ok(v)
    }
    let files=page.parts.iter().try_fold(bytes.len(),|left,p|left.checked_sub(p.bytes));
    let (bytes,parts)=bytes.split_at_checked(page.bytes).filter(|_|files==Some(page.bytes)).ok_or_else(||format!("invalid geometry page {}",page.id))?;
    if world::digest(bytes)!=page.digest{return Err(format!("invalid geometry page {}",page.id))}
    let mut cursor=bytes;
    let header=list::<u32>(&mut cursor,5)?;
    // The digest says that this is the page of the list. Older builds have its number here too.
    if header[1]!=0&&header[1]!=page.id||[header[0],header[2],header[3],header[4]]!=[MAGIC,page.vertex_count,page.index_count,page.cluster_count]{return Err("invalid art header".into())}
    let verts=list::<Vertex>(&mut cursor,header[2])?;
    let indices=list::<u32>(&mut cursor,header[3])?;
    let clusters=list::<Cluster>(&mut cursor,header[4])?;
    let gas=page.read_gas(&mut cursor)?;
    let mut visuals=if page.parts.is_empty(){crate::visual::Stream::packed_for(cursor,native)?}else{foundation::whole(page,cursor,parts,native)?};
    drop(all);
    visuals.finish(native)?;
    if visuals.blocks()!=page.visual_blocks as usize||visuals.vertices.len()!=page.visual_vertices as usize||visuals.indices.len()!=page.visual_indices as usize||indices.iter().any(|i|*i>=header[2])||clusters.iter().any(|c|
        !c.valid_range(page.id,header[3])||c.sphere.iter().any(|v|!v.is_finite()))||
        // A page with optional suffixes is packed in draw order. Check
        // every adjacent range, including later ordinary spans that could
        // otherwise point backwards into another object's suffix.
        (clusters.iter().any(|c|c.support_indices()!=0)&&clusters.windows(2).any(|pair|
            pair[0].coarse[0]+pair[0].fallback_indices()>pair[1].coarse[0])){
        return Err("invalid art ranges".into())
    }
    Ok(Self{mesh:Mesh{verts,indices,..Default::default()},clusters,visuals,gas})
 }
}
/// The world pose an entity is authored with. The way up to the root is a list
/// rather than calls, since a scene sets no limit to it.
pub fn entity_matrix(project:&Project,e:&world::Entity)->Mat4{
    let local=|e:&world::Entity|{
        let t=&e.components.transform;
        let mut pos=Vec3::from_array(t.translation);
        if e.parent.is_none(){pos.y+=project.game.terrain().height(pos.x,pos.z)}
        Mat4::from_scale_rotation_translation(Vec3::from_array(t.scale),Quat::from_array(t.rotation).normalize(),pos)
    };
    // No way up is longer than the scene, unless it is a loop.
    let parent=|e:&&world::Entity|e.parent.as_ref().and_then(|id|project.by_id(id));
    let chain:Vec<_>=std::iter::successors(Some(e),parent).take(project.scene.entities.len()+1).map(local).collect();
    chain.into_iter().rev().reduce(|a,b|a*b).unwrap()
}

#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn a_long_chain_of_parents_needs_no_more_stack_than_a_short_one(){
    let n=4096;
    let mut p=world::fixtures::example();
    p.scene.entities=(0..n).map(|i|serde_json::from_value(serde_json::json!({"id":format!("n{i}"),"name":"Link",
        "components":{"Transform":{"translation":[0.25,0.5,0]}}})).unwrap()).collect();
    for i in 1..n{p.scene.entities[i].parent=Some(format!("n{}",i-1))}
    let ground=p.game.terrain().height(0.25,0.);
    // The main thread of a program on Windows has this much.
    let end=std::thread::Builder::new().stack_size(1<<20).spawn(move||entity_matrix(&p,&p.scene.entities[n-1])).unwrap().join().unwrap();
    assert!(end.w_axis.abs_diff_eq(vec4(n as f32*0.25,n as f32*0.5+ground,0.,1.),0.01),"{end}");
 }
 #[test]fn area_sources_pack_into_unused_point_fields(){
    let light:world::Light=serde_json::from_value(serde_json::json!({"color":"#ffffff","radius":5,"lumens":100,"scattering":0.5,
        "source":{"kind":"rect","width":2,"height":0.5}})).unwrap();
    let turn=Quat::from_rotation_y(0.7)*Quat::from_rotation_x(-1.1);
    let m=Mat4::from_scale_rotation_translation(Vec3::splat(3.),turn,vec3(1.,2.,3.));
    let lamp=Radiance::local(&light,m);
    assert_eq!(lamp.shape_kind(),SHAPE_RECT);
    assert_eq!((lamp.cone[0],lamp.cone[1],lamp.direction[3],lamp.cone[3]),(0.,0.5,1.,0.25));
    let normal=Vec3::from_slice(&lamp.direction[..3]);
    assert!(normal.distance(turn*Vec3::NEG_Z)<1e-5);
    // Unpack as area.wgsl does and recover the width axis.
    let (b1,b2)=basis(normal);
    let angle=lamp.cone[2]-8.*SHAPE_RECT as f32;
    let tangent=b1*angle.cos()+b2*angle.sin();
    assert!(tangent.distance(turn*Vec3::X)<1e-4,"{tangent}");
    for n in [Vec3::Z,Vec3::NEG_Z,Vec3::Y,vec3(0.3,-0.8,0.52).normalize()]{
        let (a,b)=basis(n);
        assert!(a.dot(b).abs()<1e-6&&a.dot(n).abs()<1e-6&&(a.length()-1.).abs()<1e-6&&b.cross(n).dot(a)>0.);
    }
    let tube:world::Light=serde_json::from_value(serde_json::json!({"color":"#ffffff","radius":5,"lumens":100,
        "source":{"kind":"tube","length":1.5,"radius":0.03}})).unwrap();
    let lamp=Radiance::local(&tube,Mat4::from_rotation_z(0.5));
    assert_eq!((lamp.shape_kind(),lamp.direction[3],lamp.cone[3]),(SHAPE_TUBE,0.75,0.03));
    assert!(Vec3::from_slice(&lamp.direction[..3]).distance(vec3(0.5f32.cos(),0.5f32.sin(),0.))<1e-5);
    // A point stays as it was, so existing manifests and hashes keep their bytes.
    let point:world::Light=serde_json::from_value(serde_json::json!({"color":"#ffffff","radius":5,"lumens":100})).unwrap();
    assert_eq!(Radiance::local(&point,Mat4::IDENTITY).shape_kind(),0);
    assert_eq!(serde_json::to_value(Radiance::local(&point,Mat4::IDENTITY)).unwrap().as_object().unwrap().len(),2);
 }
 #[test]fn profiles_pack_above_the_shape_with_their_frame(){
    let light:world::Light=serde_json::from_value(serde_json::json!({"color":"#ffffff","radius":8,"lumens":1000,
        "spot":{"inner":20,"outer":60,"direction":[0,-1,0]},"source":{"kind":"sphere","radius":0.05}})).unwrap();
    let turn=Quat::from_rotation_y(0.4);
    let m=Mat4::from_rotation_translation(turn,vec3(0.,3.,0.));
    let mut lamp=Radiance::local(&light,m);
    lamp.profile(m,5,true,30.);
    assert_eq!(lamp.shape_kind(),SHAPE_SPHERE);
    let (layer,projected,angle)=lamp.profile_code().unwrap();
    assert_eq!((layer,projected),(5,true));
    // The frame's first axis is local X, turned 30 degrees about the beam
    // towards the second, as sources.wgsl unpacks it.
    let axis=Vec3::from_slice(&lamp.direction[..3]);
    let (b1,b2)=basis(axis);
    let x=b1*angle.cos()+b2*angle.sin();
    let local_x=turn*Vec3::X;
    let y=local_x.cross(axis);
    assert!(x.distance(local_x*30f32.to_radians().cos()+y*30f32.to_radians().sin())<1e-3,"{x}");
    // The lamp keeps the plain spot's power: the shader scales it by the
    // profile only while profiles are on.
    let mut lamp=Radiance::local(&light,m);
    let plain=lamp.color_watts;
    lamp.profile(m,63,false,0.);
    assert_eq!((lamp.profile_code().unwrap().0,lamp.profile_code().unwrap().1,lamp.shape_kind()),(63,false,SHAPE_SPHERE));
    assert_eq!(lamp.color_watts,plain);
    let mut high=Radiance::local(&light,m);
    let max_layer=world::light_profile::MAX_PROFILES as u32 - 1;
    high.profile(m,max_layer,true,45.);
    assert_eq!((high.profile_code().unwrap().0,high.profile_code().unwrap().1,high.shape_kind()),(max_layer,true,SHAPE_SPHERE));
    // A point light takes no profile.
    let point:world::Light=serde_json::from_value(serde_json::json!({"color":"#ffffff","radius":5,"lumens":100})).unwrap();
    let mut lamp=Radiance::local(&point,Mat4::IDENTITY);
    lamp.profile(Mat4::IDENTITY,0,false,0.);
    assert!(lamp.profile_code().is_none());
 }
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
 #[test]fn a_page_has_no_number_and_older_ones_still_open(){
    let mut g=Geometry::default();let mut m=Mesh::default();m.cuboid(Vec3::ZERO,Vec3::ONE,0xabcdef);
    g.add(&m,43,40,CAST,30);
    let (page,bytes)=g.encode(40,"",40);
    let page=page.by_contents();
    assert_eq!((page.name.as_str(),&bytes[4..8]),(&page.digest[..32],&[0;4][..]));
    assert_eq!(g.encode(41,"",41).1,bytes);
    assert!(Geometry::decode(&page,&bytes).is_ok());
    // A page of an older build has its number in it, and only the right one opens.
    for (number,opens) in [(40u32,true),(41,false)]{
        let mut older=bytes.clone();older[4..8].copy_from_slice(&number.to_le_bytes());
        let listed=Page{name:"models-40".into(),digest:world::digest(&older),..page.clone()};
        assert_eq!(Geometry::decode(&listed,&older).is_ok(),opens,"{number}");
        assert!(Geometry::decode(&page,&older).is_err(),"the digest is another one");
    }
    let two=Manifest{pages:vec![page.clone(),Page{id:41,..page.clone()},Page{name:"foundation".into(),..page.clone()}],..Default::default()};
    assert_eq!(two.page_names(),[page.name.as_str(),"foundation"]);
    let listed=Manifest::listed(&serde_json::to_vec(&two).unwrap()).unwrap();
    assert_eq!(listed,[(40,page.digest.clone()),(41,page.digest.clone()),(40,page.digest)]);
    assert_eq!((Manifest::listed(b"{}"),Manifest::listed(b"half {")),(Some(vec![]),None));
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
