//! Source skeleton to the engine's compact motion palette. The retained joint list
//! is explicit. For example, finger influences collapse to the nearest retained hand.
use anyhow::{Result,ensure,Context,bail};
use art::{Mesh,VERTEX_BYTES,ensemble::{Key,Animation,Outfit,ClipInfo,Info,PALETTE},mat};
use glam::{Mat4,Vec2,Vec3,Quat};
use gltf::animation::{Interpolation,util::ReadOutputs};
use serde_json::{Value,json};
use crate::{error::Args,surfaces::{self,Maps}};
use std::{path::Path,collections::BTreeMap};
const HUMAN:&[&str]=&[
 "pelvis","spine_01","spine_02","spine_03","neck_01","head",
 "clavicle_l","upperarm_l","lowerarm_l","hand_l","pauldron_l",
 "clavicle_r","upperarm_r","lowerarm_r","hand_r","pauldron_r",
 "thigh_l","calf_l","foot_l","ball_l","thigh_r","calf_r","foot_r","ball_r",
 "fauld_bl","fauld_br","fauld_fl","fauld_fr","fauld_sl","fauld_sr"
];
pub fn simplify(m:&Mesh,triangles:usize)->Result<Mesh>{
    use meshopt::{VertexDataAdapter,SimplifyOptions as S};
    let adapter=VertexDataAdapter::new(bytemuck::cast_slice(&m.verts),VERTEX_BYTES,0)?;
    let mut attr=Vec::with_capacity(m.verts.len()*5);
    for v in &m.verts{
        attr.extend([v.normal[0]as f32/127.,v.normal[1]as f32/127.,v.normal[2]as f32/127.,
           v.uv[0]as f32/65535.,v.uv[1]as f32/65535.]);
    }
    let target=(triangles.max(1)*3).min(m.indices.len());
    let mut idx=if target==m.indices.len(){m.indices.clone()}else{
        meshopt::simplify_with_attributes_and_locks(&m.indices,&adapter,&attr,&[0.005,0.005,0.005,0.058,0.058],20,&vec![false;m.verts.len()],
            target,1.0,S::Permissive|S::Regularize|S::Prune,None)
    };
    if idx.len()>target.saturating_mul(3)||idx.is_empty(){
        idx=meshopt::simplify_sloppy(&m.indices,&adapter,target,1.,None);
    }
    if idx.is_empty(){return Ok(Mesh::default())}
    let mut idx=meshopt::optimize_vertex_cache(&idx,m.verts.len());
    let mut mesh=Mesh::default();
    mesh.verts=meshopt::optimize_vertex_fetch(&mut idx,&m.verts);
    mesh.indices=idx;
    Ok(mesh)
}

#[derive(Clone,Copy)]
struct Local{q:Quat,p:Vec3,s:Vec3}
impl Local{fn matrix(self)->Mat4{Mat4::from_scale_rotation_translation(self.s,self.q,self.p)}}
enum Curve{Rotation(Vec<Quat>),Position(Vec<Vec3>),Scale(Vec<Vec3>)}
struct Channel{node:usize,times:Vec<f32>,curve:Curve,step:bool}
impl Channel{
    fn sample(&self,time:f32,dst:&mut[Local]){
        let i=self.times.partition_point(|t|*t<=time).saturating_sub(1);
        let j=(i+1).min(self.times.len()-1);
        let f=if i==j||self.step{0.}else{((time-self.times[i])/(self.times[j]-self.times[i]).max(0.00001)).clamp(0.,1.)};
        let x=&mut dst[self.node];
        match &self.curve{
            Curve::Position(v)=>x.p=v[i].lerp(v[j],f),
            Curve::Rotation(v)=>x.q=v[i].lerp(v[j],f),
            Curve::Scale(v)=>x.s=v[i].lerp(v[j],f)
        }
    }
}
fn global(local:&[Local],parents:&[Option<usize>],i:usize)->Result<Mat4>{
    let mut m=local[i].matrix();let mut current=i;
    for _ in 0..64{
        if let Some(parent)=parents[current]{m=local[parent].matrix()*m;current=parent;}
        else{return Ok(m)}
    }
    bail!("model hierarchy depth exceeded")
}
struct Skeleton{
    base:Vec<Local>,parents:Vec<Option<usize>>,indices:Vec<usize>,inverse:Vec<Mat4>,
    remap:Vec<usize>,names:Vec<String>,rest:Vec<[f32;3]>,
}
fn blob<'a>(f:&'a gltf::Gltf,b:gltf::Buffer<'_>)->Option<&'a[u8]>{
    if b.index()==0{f.blob.as_deref()}else{None}
}
impl Skeleton{
    fn read(f:&gltf::Gltf,spec:&Value)->Result<Self>{
        let skin=f.skins().next().context("missing glTF skin")?;
        ensure!(f.skins().len()==1&&f.nodes().len()<=2048,"requires a single rig and at most 2048 nodes");
        let mut base=vec![];let mut parents=vec![None;f.nodes().len()];
        for n in f.nodes(){
            let (t,r,s)=n.transform().decomposed();
            base.push(Local{p:Vec3::from_array(t),q:Quat::from_array(r).normalize(),s:Vec3::from_array(s)});
            for child in n.children(){ensure!(parents[child.index()].replace(n.index()).is_none(),"multiple parents in rig")}
        }
        let joints=skin.joints().collect::<Vec<_>>();
        let ibm=skin.reader(|b|blob(f,b)).read_inverse_bind_matrices().context("expected inverse bind transforms")?.map(|b|Mat4::from_cols_array_2d(&b)).collect::<Vec<_>>();
        ensure!(ibm.len()==joints.len()&&ibm.len()<=256,"invalid joint count");
        let names=if let Some(v)=spec.get("joints"){serde_json::from_value(v.clone())?}else{HUMAN.iter().map(|s|s.to_string()).collect::<Vec<String>>()};
        ensure!(!names.is_empty()&&names.len()<=PALETTE,"invalid destination joint count");
        let mut indices=vec![];let mut inverse=vec![];let mut rest=vec![];
        for name in &names{
            let index=joints.iter().position(|j|j.name()==Some(name.as_str())).with_context(||format!("missing joint {name}"))?;
            indices.push(joints[index].index());inverse.push(ibm[index]);rest.push(ibm[index].inverse().w_axis.truncate().to_array());
        }
        let mut remap=vec![];
        for joint in &joints{
            let mut x=joint.index();let mut value=0;
            for _ in 0..64{
                if let Some(i)=indices.iter().position(|j|*j==x){value=i;break}
                let Some(p)=parents[x]else{break};x=p;
            }
            remap.push(value)
        }
        Ok(Self{base,parents,indices,inverse,remap,names,rest})
    }
    fn clip(&self,file:&gltf::Gltf,spec:&Value)->Result<(ClipInfo,Vec<Key>)>{
        let name=spec.text("name")?;
        let animation=file.animations().find(|a|a.name()==Some(name)).with_context(||format!("unknown animation {name}"))?;
        let mut curves=vec![];let mut end: f32=0.;
        for channel in animation.channels(){
            let reader=channel.reader(|b|blob(file,b));
            let times=reader.read_inputs().context("missing clip timing")?.collect::<Vec<_>>();
            ensure!(times.len()<=16384&&!times.is_empty()&&times.windows(2).all(|t|t[0]<t[1]),"invalid clip times");
            end=end.max(*times.last().unwrap());
            let n=times.len();
            let curve=match reader.read_outputs().context("missing clip values")?{
                ReadOutputs::Translations(v)=>{ensure!(v.len()==n,"unsupported translation curve");Curve::Position(v.map(Vec3::from_array).collect())}
                ReadOutputs::Rotations(v)=>{let qs=v.into_f32().map(|q|Quat::from_array(q).normalize()).collect::<Vec<_>>();ensure!(qs.len()==n,"unsupported rotation curve");Curve::Rotation(qs)}
                ReadOutputs::Scales(v)=>{ensure!(v.len()==n,"unsupported scale curve");Curve::Scale(v.map(Vec3::from_array).collect())}
                _=>continue
            };
            let step=channel.sampler().interpolation()==Interpolation::Step;
            curves.push(Channel{node:channel.target().node().index(),curve,times,step});
        }
        let samples=spec.int("samples",64)?as usize;
        let start=spec["start"].as_f64().unwrap_or(0.)as f32;
        let length=spec["length"].as_f64().map_or(end-start,|x|x as f32);
        let stride=spec["stride"].as_f64().unwrap_or(0.)as f32;
        ensure!((1..=512).contains(&samples)&&start>=0.&&length>0.&&start+length<=end+0.01,"clip range invalid for {name} ({end} s)");
        let mut out=vec![];
        for i in 0..samples{
            let t=start+length*(i as f32/samples as f32);
            let mut nodes=self.base.clone();
            for c in &curves{c.sample(t,&mut nodes)}
            for (j,&idx) in self.indices.iter().enumerate(){
                let m=global(&nodes,&self.parents,idx)?*self.inverse[j];
                ensure!(m.is_finite()&&(m.determinant()-1.).abs()<0.09,"a skinned joint has nonrigid transforms");
                out.push(Key::new(m));
            }
        }
        Ok((ClipInfo{name:name.into(),length,samples,stride},out))
    }
}
fn load(file:&gltf::Gltf,t:gltf::Texture<'_>)->Result<image::RgbaImage>{
    let gltf::image::Source::View{view,..}=t.source().source()else{bail!("embed all images in the binary")};
    let bytes=blob(file,view.buffer()).context("missing image buffer")?;
    let slice=bytes.get(view.offset()..view.offset()+view.length()).context("invalid image range")?;
    surfaces::rgba(slice)
}
pub fn material(file:&gltf::Gltf,m:gltf::Material<'_>)->Result<Maps>{
    let p=m.pbr_metallic_roughness();
    Ok(Maps{
        color:p.base_color_texture().map(|t|load(file,t.texture())).transpose()?,
        normal:m.normal_texture().map(|t|load(file,t.texture())).transpose()?,
        orm:p.metallic_roughness_texture().map(|t|load(file,t.texture())).transpose()?,
        ..Default::default()
    })
}
fn influences(s:&Skeleton,weights:&[Vec<[f32;4]>],joints:&[Vec<[u16;4]>],i:usize)->Result<([u8;4],[u8;3])>{
    let mut mix=[0f32;PALETTE];
    for (w,j)in weights.iter().zip(joints){
        for (&weight,&joint)in w[i].iter().zip(&j[i]){
            if weight>0.{
                let k=*s.remap.get(joint as usize).context("joint index out of range")?;
                mix[k]+=weight;
            }
        }
    }
    let mut keys=[(0usize,0f32);4];
    for (joint,&weight) in mix.iter().enumerate(){
        if weight<=keys[3].1{continue}
        keys[3]=(joint,weight);
        keys.sort_by(|a,b|b.1.total_cmp(&a.1))
    }
    let sum=keys.iter().map(|v|v.1).sum::<f32>();
    ensure!(sum.is_finite()&&sum>0.,"missing skin weights");
    let ids=keys.map(|v|v.0 as u8);
    let mut remain=255u8;
    let packed=std::array::from_fn(|i|{
        let value=if i==2&&keys[3].1==0.{remain}else{((keys[i].1*255./sum).round() as u8).min(remain)};
        remain-=value;value
    });
    Ok((ids,packed))
}
fn skin_mesh(file:&gltf::Gltf,p:gltf::Primitive<'_>,s:&Skeleton,slot:u8)->Result<Mesh>{
    ensure!(p.mode()==gltf::mesh::Mode::Triangles,"only triangle meshes can be rigged");
    let reader=p.reader(|b|blob(file,b));
    let positions=reader.read_positions().context("missing vertex positions")?;
    let n=positions.len();ensure!(n<600_000,"too many source vertices");
    let normals=reader.read_normals().context("missing vertex normals")?.collect::<Vec<_>>();
    let uv=reader.read_tex_coords(0).context("missing primary UV coordinates")?.into_f32().collect::<Vec<_>>();
    ensure!(uv.len()==n&&normals.len()==n,"inconsistent attributes");
    let mut joints=vec![];let mut weights=vec![];
    for k in 0..2{
        if let (Some(js),Some(ws))=(reader.read_joints(k),reader.read_weights(k)){
            let j=js.into_u16().collect::<Vec<_>>();let w=ws.into_f32().collect::<Vec<_>>();
            ensure!(j.len()==n&&w.len()==n,"inconsistent skin weights");joints.push(j);weights.push(w);
        }
    }
    let mut mesh=Mesh::default();
    let indices=reader.read_indices().context("skinned meshes must use triangle indices")?.into_u32().collect::<Vec<_>>();
    ensure!(indices.len()%3==0&&indices.len()<3_000_000&&indices.iter().all(|i|(*i as usize)<n),"invalid skin index");
    mesh.indices=indices;
    for (i,position)in positions.enumerate(){
        let v=Vec3::from_array(position);let norm=Vec3::from_array(normals[i]);
        let tex=Vec2::from_array(uv[i]);
        ensure!(v.is_finite()&&norm.is_finite()&&tex.is_finite(),"nonfinite skin attributes");
        let (ids,mix)=influences(s,&weights,&joints,i)?;
        mesh.vert(v,norm,mat(0xffffff,32+slot),tex);
        let dst=mesh.verts.last_mut().unwrap();
        dst.tag=u32::from_le_bytes(ids);
        dst.finish=[mix[0],mix[1],32+slot,mix[2]];
    }
    Ok(mesh)
}
pub fn embedded(bytes:&[u8])->Result<gltf::Gltf>{
    crate::model::pipeline::check_gltf(bytes)?;
    let file=gltf::Gltf::from_slice(bytes)?;
    let binary=file.blob.as_ref().context("a GLB with embedded data is required")?;
    ensure!(file.buffers().len()==1&&file.views().len()<=65536,"unexpected source buffers");
    for v in file.views(){ensure!(v.offset().checked_add(v.length()).is_some_and(|end|end<=binary.len()),"invalid view bounds");}
    for a in file.accessors(){
        ensure!(a.sparse().is_none(),"expand sparse data first");
        let view=a.view().context("missing buffer view")?;let stride=view.stride().unwrap_or(a.size());
        ensure!((1..=3_000_000).contains(&a.count())&&(a.size()..=252).contains(&stride)&&
            a.offset().checked_add(stride*(a.count()-1)+a.size()).is_some_and(|n|n<=view.length()),"invalid animation asset range");
    }
    Ok(file)
}
fn convert(file:&gltf::Gltf,settings:&Value,slots:&BTreeMap<usize,u8>)->Result<Outfit>{
    let skeleton=Skeleton::read(file,settings)?;
    let mut clips=vec![];let mut specs=vec![];
    for spec in settings["clips"].as_array().context("clip list required")?{
        let (meta,samples)=skeleton.clip(file,spec)?;
        specs.push(meta);clips.push(samples);
    }
    let mut lod:[Mesh;3]=std::array::from_fn(|_|Mesh::default());
    let kind=settings.opt("actor").unwrap_or("human");
    let budgets:[usize;3]=settings.get("triangles").map(|v|serde_json::from_value(v.clone())).transpose()?.unwrap_or([23500,4430,840]);
    let mut parts=vec![];let mut score=0.;
    for node in file.nodes(){
        if node.skin().is_none(){continue}
        if let Some(m)=node.mesh(){
            for primitive in m.primitives(){
                let Some(slot)=primitive.material().index().and_then(|s|slots.get(&s))else{continue};
                let mesh=skin_mesh(file,primitive,&skeleton,*slot)?;
                let weight=(mesh.indices.len()as f32).powf(0.84);
                score+=weight;
                parts.push((mesh,weight))
            }
        }
    }
    ensure!(!parts.is_empty(),"no matching skinned model");
    for (mesh,weight) in parts{
        let mut src=mesh;
        for (i,model) in lod.iter_mut().enumerate(){
            let count=((budgets[i]as f32*weight/score).round()as usize).clamp(12,50_000);
            let part=simplify(&src,count)?;
            model.join(&part);
            src=part;
            if src.indices.is_empty(){break}
        }
    }
    let n=skeleton.names.len();
    ensure!((kind=="human"&&n==HUMAN.len()&&specs.len()>=4)||(kind=="horse"&&n>0&&!specs.is_empty()),"unsupported actor configuration");
    let info=Info{kind:kind.into(),names:skeleton.names,rest:skeleton.rest,clips:specs,
        vertices:std::array::from_fn(|i|lod[i].verts.len()),indices:std::array::from_fn(|i|lod[i].indices.len())};
    Ok(Outfit{body:Animation{info,clips},lod})
}
pub fn import(root:&Path,p:&mut world::Project,a:&Value)->Result<Value>{
    let (meta,raw)=surfaces::local_source(root,a.text("digest")?)?;
    let bytes=if raw.starts_with(b"PK"){
        surfaces::archive(&raw)?.into_iter().find(|(path,_)|path.ends_with(".glb")).context("missing GLB")?.1
    }else{raw};
    let file=embedded(&bytes)?;
    let key=a.text("id")?;
    let settings=&a["settings"];let slots:BTreeMap<usize,u8>=serde_json::from_value(settings["materials"].clone())?;
    ensure!(!slots.is_empty()&&slots.values().all(|v|*v<32),"choose the material slot mapping");
    let detail=surfaces::texture_edge(settings)?;
    ensure!(slots.keys().all(|i|*i<file.materials().len()),"material slot mapping references a missing GLB material");
    let outfit=convert(&file,settings,&slots)?;
    let encoded=outfit.encode().map_err(anyhow::Error::msg)?;
    let verified=Outfit::decode(&encoded).map_err(anyhow::Error::msg)?;
    for m in file.materials(){
        if let Some((k,&slot))=m.index().and_then(|i|slots.get(&i).map(|v|(i,v))){
            let maps=material(&file,m)?;
            let flags=if verified.body.info.kind=="human"{art::material::ARMOUR}else{art::material::FUR};
            let mut opts=json!({"slot":slot,"flags":flags,"importer":1,"material":k});
            if detail>512{opts["textureEdge"]=json!(detail)}
            let tile=maps.encode(slot as u32,flags,&opts)?;
            if detail>512{
                opts["levels"]=json!(art::material::parse(&tile).map_err(anyhow::Error::msg)?.iter().map(|t|t.edge).collect::<Vec<_>>());
            }
            surfaces::stage(root,p,&format!("{key}-{k}"),&meta,"surface",&tile,&opts,a.flag("dryRun"))?;
        }
    }
    let mut opts=settings.clone();opts["actor"]=json!(verified.body.info.kind);opts["importer"]=json!(1);
    let mut result=surfaces::stage(root,p,key,&meta,"actor",&encoded,&opts,a.flag("dryRun"))?;
    result["skeleton"]=json!(verified.body.info);Ok(result)
}
