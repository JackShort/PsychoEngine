//! In-memory FBX adapter. No source path, external textures or scene code are opened.
 use anyhow::{Result,ensure};
 use serde_json::{json,Value};
 use glam::{Mat4,Vec3,vec3};
 use ufbx as f;
 fn limits()->f::AllocatorOpts{f::AllocatorOpts{memory_limit:384*1024*1024,allocation_limit:3_000_000,..Default::default()}}
 pub fn load(bytes:&[u8])->Result<f::SceneRoot>{
    let opts=f::LoadOpts{
        target_axes:f::axes_right_handed_y_up(),target_unit_meters:1.,ignore_embedded:true,load_external_files:false,
        ignore_missing_external_files:true,generate_missing_normals:true,normalize_normals:true,clean_skin_weights:true,
        node_depth_limit:96,temp_allocator:limits(),result_allocator:limits(),file_format:f::FileFormat::Fbx,
        ..Default::default()
    };
    let scene=f::load_memory(bytes,opts).map_err(|e|anyhow::anyhow!("FBX load failed {e:?}"))?;
    ensure!(scene.nodes.len()<=8192&&scene.meshes.len()<=2048&&scene.skin_clusters.len()<=2048,"FBX scene hierarchy too large");
    ensure!(scene.meshes.iter().map(|m|m.num_triangles).sum::<usize>()<=3_000_000,"FBX triangle limit exceeded");
    Ok(scene)
 }
 fn vec(p:f::Vec3)->Vec3{vec3(p.x as f32,p.y as f32,p.z as f32)}
 fn matrix(m:f::Matrix)->Mat4{
    Mat4::from_cols_array(&[m.m00 as f32,m.m10 as f32,m.m20 as f32,0.,
        m.m01 as f32,m.m11 as f32,m.m21 as f32,0.,
        m.m02 as f32,m.m12 as f32,m.m22 as f32,0.,
        m.m03 as f32,m.m13 as f32,m.m23 as f32,1.])
 }
 fn point(m:f::Matrix)->[f32;3]{matrix(m).w_axis.truncate().to_array()}
 pub fn inspect(bytes:&[u8])->Result<Value>{
    let scene=load(bytes)?;
    let mut parts=vec![];
    for n in &scene.nodes{
        let Some(mesh)=n.mesh.as_ref()else{continue};
        let transform=matrix(n.geometry_to_world);
        let mut lo=Vec3::splat(f32::MAX);let mut hi=-lo;
        for pt in &mesh.vertices{let p=transform.transform_point3(vec(*pt));lo=lo.min(p);hi=hi.max(p);}
        let mats=n.materials.iter().map(|m|m.element.name.to_string()).collect::<Vec<_>>();
        let mut bones=vec![];
        for s in &mesh.skin_deformers{
            for c in &s.clusters{
                let Some(node)=&c.bone_node else{continue};
                bones.push(json!({"id":node.element.typed_id,"name":node.element.name.as_ref(),"bind":point(c.bind_to_world),"current":point(node.node_to_world),"weights":c.num_weights}));
            }
        }
        parts.push(json!({"name":n.element.name.as_ref(),"id":n.element.typed_id,"triangles":mesh.num_triangles,
            "vertices":mesh.num_vertices,"materials":mats,"min":lo.to_array(),"max":hi.to_array(),"joints":bones,
            "uv":mesh.vertex_uv.exists,"maxFace":mesh.max_face_triangles}))
    }
    Ok(json!({"meshes":parts,"time":[scene.anim.time_begin,scene.anim.time_end],"nodes":scene.nodes.len(),"materials":scene.materials.len()}))
 }
use art::{Mesh,vec2,mat,ensemble::{Info,Key,Animation,Outfit,ClipInfo,PALETTE}};
use crate::{error::Args,actors,surfaces};
use std::{path::Path,collections::BTreeMap};
use anyhow::Context;
fn packed(weights:[f32;PALETTE])->Result<([u8;4],[u8;3])>{
    let mut influence=[(0,0.);4];
    for (i,weight) in weights.into_iter().enumerate(){
        if weight<=influence[3].1{continue}
        influence[3]=(i as u8,weight);influence.sort_by(|a,b|b.1.total_cmp(&a.1));
    }
    let total=influence.iter().map(|v|v.1).sum::<f32>();
    ensure!(total>0.&&total.is_finite(),"invalid joint weights");
    let mut left=255u8;
    let mix=std::array::from_fn(|j|{
        let value=if j==2&&influence[3].1==0.{left}else{((influence[j].1*255./total).round()as u8).min(left)};
        left-=value;value
    });
    Ok((influence.map(|v|v.0),mix))
}
#[derive(Clone)]
struct Weights{
    verts:Vec<([u8;4],[u8;3])>,
}
impl Weights{
    fn extract(skin:&f::SkinDeformer,indices:&[usize],count:usize)->Result<Self>{
        let mut remap=vec![];
        for c in &skin.clusters{
            let mut bone=c.bone_node.as_deref();
            let mut parent=0;
            while let Some(node)=bone{
                if let Some(i)=indices.iter().position(|id|*id==node.element.typed_id as usize){parent=i;break}
                bone=node.parent.as_deref();
            }
            remap.push(parent)
        }
        ensure!(skin.vertices.len()==count,"skin vertex count mismatch");
        let mut verts=Vec::with_capacity(count);
        for v in &skin.vertices {
            let range=v.weight_begin as usize..(v.weight_begin as usize+v.num_weights as usize);
            let mut mix=[0f32;PALETTE];
            for w in skin.weights.get(range).context("invalid weight range")?{
                mix[*remap.get(w.cluster_index as usize).context("invalid skin cluster")?]+=w.weight as f32;
            }
            if v.num_weights==0{mix[0]=1.}
            verts.push(packed(mix)?)
        }
        Ok(Self{verts})
    }
}
fn mesh(source:&f::Mesh,xf:Mat4,slot:u8,skin:Option<&Weights>,omit:&[[u32;2]])->Result<Mesh>{
    ensure!(source.num_indices<4_500_000&&source.max_face_triangles<=4096,"FBX mesh exceeds the geometry budget");
    ensure!(source.vertex_uv.exists&&source.vertex_normal.exists&&xf.determinant().abs()>1e-14,"expected nondegenerate geometry with normals and UV0");
    ensure!(slot<32,"invalid material slot");
    let normal=xf.inverse().transpose();
    let mut m=Mesh::default();
    let (origin,tiles)=crate::prototype::texture_domain(source.vertex_uv.values.iter().map(|v|vec2(v.x as f32,1.-v.y as f32)))?;
    if skin.is_none(){m.bone(tiles);}
    let mut temp=vec![0;source.max_face_triangles*3];
    let mut dedup=BTreeMap::new();
    for face in &source.faces{
        if face.num_indices<3 {continue}
        let count=if face.num_indices==3{temp[..3].copy_from_slice(&[face.index_begin,face.index_begin+1,face.index_begin+2]);1}
            else{source.triangulate_face(&mut temp,*face)as usize};
        for tri in temp[..count*3].chunks_exact(3){
            if !omit.is_empty()&&tri.iter().any(|&i|{
                let p=source.vertex_indices[i as usize];omit.iter().any(|[lo,hi]|(*lo..=*hi).contains(&p))
            }){continue}
            for &i in tri{
                let j=i as usize;
                let vertex=source.vertex_indices[j];
                let key=(vertex,source.vertex_normal.indices[j],source.vertex_uv.indices[j]);
                if let Some(&k)=dedup.get(&key){m.indices.push(k);continue}
                let pos=xf.transform_point3(vec(source.vertex_position[j]));
                let norm=normal.transform_vector3(vec(source.vertex_normal[j])).normalize_or(Vec3::Y);
                let uv=source.vertex_uv[j];let coord=(vec2(uv.x as f32,1.-uv.y as f32)-origin)/tiles as f32;
                ensure!(pos.is_finite()&&norm.is_finite()&&coord.is_finite(),"invalid FBX attributes");
                let idx=m.vert(pos,norm,mat(0xffffff,32+slot),coord);
                if let Some(s)=skin{
                    let (ids,mix)=s.verts[vertex as usize];
                    let v=&mut m.verts[idx as usize];v.tag=u32::from_le_bytes(ids);
                    v.finish=[mix[0],mix[1],32+slot,mix[2]];
                }
                dedup.insert(key,idx);
                m.indices.push(idx)
            }
        }
    }
    ensure!(!m.indices.is_empty(),"empty FBX mesh");
    Ok(m)
}
pub fn mount(bytes:&[u8],options:&Value,slot:u8)->Result<Outfit>{
    let scene=load(bytes)?;
    ensure!(scene.meshes.len()==1,"a single skinned quadruped mesh is required");
    let source=&scene.meshes[0];
    let skin=source.skin_deformers.first().context("missing FBX skin")?;
    let names:Vec<String>=serde_json::from_value(options["joints"].clone())?;
    ensure!(names.len()==PALETTE,"expected 32 joints for the mount profile");
    let scale=options["scale"].as_f64().unwrap_or(1.)as f32;
    let angle=options["bindPitch"].as_f64().unwrap_or(0.)as f32;
    let offset:[f32;3]=serde_json::from_value(options.get("offset").cloned().unwrap_or_else(||json!([0,0,0])))?;
    ensure!((0.001..=100.).contains(&scale),"invalid scene scale");
    let bind=Mat4::from_scale(Vec3::splat(scale))*Mat4::from_rotation_x(angle);
    let animated=Mat4::from_translation(offset.into())*Mat4::from_scale(Vec3::splat(scale));
    let root=skin.clusters.first().context("no skin clusters")?;
    let model=bind*matrix(root.bind_to_world)*matrix(root.geometry_to_bone);
    let mut indices=vec![];let mut inverse=vec![];let mut rest=vec![];
    for name in &names{
        let joint=skin.clusters.iter().find(|c|c.bone_node.as_ref().is_some_and(|b|b.element.name.as_ref()==name.as_str())).with_context(||format!("FBX joint {name} missing"))?;
        let index=joint.bone_node.as_ref().unwrap().element.typed_id as usize;
        let world=bind*matrix(joint.bind_to_world);
        indices.push(index);inverse.push(world.inverse());rest.push(world.w_axis.truncate().to_array());
    }
    let weights=Weights::extract(skin,&indices,source.num_vertices)?;
    let omit:Vec<[u32;2]>=serde_json::from_value(options.get("omitVertices").cloned().unwrap_or_else(||json!([])))?;
    ensure!(omit.len()<128,"too many excluded ranges");
    let mut high=mesh(source,model,slot,Some(&weights),&omit)?;
    let budgets:[usize;3]=serde_json::from_value(options.get("triangles").cloned().unwrap_or_else(||json!([28000,2700,704])))?;
    if options.flag("curvature"){soften(&mut high)?;}
    if high.indices.len()>budgets[0].min(50000)*3{high=actors::simplify(&high,budgets[0].min(50000))?}
    let medium=actors::simplify(&high,budgets[1].min(12000))?;let low=actors::simplify(&medium,budgets[2].min(3000))?;
    let lod=[high,medium,low];
    let samples=options.int("samples",72)?.clamp(1,256)as usize;
    let duration=scene.anim.time_end-scene.anim.time_begin;
    ensure!((0.01..=120.).contains(&duration),"missing animation take");
    let mut keys=Vec::with_capacity(samples*names.len());
    for frame in 0..samples{
        let time=scene.anim.time_begin+duration*frame as f64/samples as f64;
        let sampled=f::evaluate_scene(&scene,&scene.anim,time,f::EvaluateOpts{temp_allocator:limits(),result_allocator:limits(),..Default::default()})
               .map_err(|e|anyhow::anyhow!("animation sampling failed {e:?}"))?;
        for (j,&index) in indices.iter().enumerate(){
            let delta=animated*matrix(sampled.nodes[index].node_to_world)*inverse[j];
            ensure!(delta.is_finite()&&(delta.determinant()-1.).abs()<0.08,"nonrigid joint {} in animation",names[j]);
            keys.push(Key::new(delta));
        }
    }
    let info=Info{kind:"horse".into(),names,rest,clips:vec![ClipInfo{name:"idle".into(),samples,length:duration as f32,stride:0.}],
        vertices:std::array::from_fn(|i|lod[i].verts.len()),indices:std::array::from_fn(|i|lod[i].indices.len())};
    Ok(Outfit{body:Animation{info,clips:vec![keys]},lod})
}
pub fn import(root:&Path,p:&mut world::Project,a:&Value)->Result<Value>{
    let (meta,raw)=surfaces::local_source(root,a.text("digest")?)?;
    let key=a.text("id")?;
    let files=surfaces::archive(&raw)?;
    let settings=&a["settings"];
    let source=files.get(settings.text("file")?).context("missing FBX member")?;
    let slot=u8::try_from(settings.int("slot",255)?)?;
    let outfit=mount(source,settings,slot)?;
    let encoded=outfit.encode().map_err(anyhow::Error::msg)?;
    let verified=Outfit::decode(&encoded).map_err(anyhow::Error::msg)?;
    let maps=surfaces::maps(&files,settings)?;
    let flags=art::material::FUR;
    let tile=maps.encode(slot as u32,flags,settings)?;
    let opts=json!({"slot":slot,"flags":flags,"importer":1,"settings":settings});
    surfaces::stage(root,p,&format!("{key}-0"),&meta,"surface",&tile,&opts,a.flag("dryRun"))?;
    let mut opts=settings.clone();opts["actor"]=json!("horse");opts["importer"]=json!(1);
    let mut result=surfaces::stage(root,p,key,&meta,"actor",&encoded,&opts,a.flag("dryRun"))?;
    result["skeleton"]=json!(verified.body.info);Ok(result)
}
pub fn part(scene:&f::Scene,spec:&Value,xf:Mat4,slot:u8)->Result<Mesh>{
    let index=spec.int("node",0)?as usize;
    let n=scene.nodes.get(index).context("missing FBX node")?;
    let m=n.mesh.as_ref().context("not a mesh node")?;
    mesh(m,xf*matrix(n.geometry_to_world),slot,None,&[])
}
/// Project edge midpoints onto tangent planes. Weld normals by position while
/// keeping UVs and skin weights separate at chart boundaries.
fn soften(m:&mut Mesh)->Result<()>{
    use art::Vertex;
    ensure!(m.indices.len()<75000&&m.verts.len()<50000,"apply curvature subdivision to a coarse mesh");
    let position=|v:&Vertex|Vec3::from_array(v.pos);
    let key=|v:&Vertex|(position(v)*100000.).round().as_ivec3().to_array();
    let unpack=|v:&Vertex|Vec3::new(v.normal[0]as f32,v.normal[1]as f32,v.normal[2]as f32).normalize_or(Vec3::Y);
    let normal=|v:Vec3|[(v.x*127.)as i8,(v.y*127.)as i8,(v.z*127.)as i8,0];
    let mut averages=BTreeMap::new();
    for v in &m.verts{*averages.entry(key(v)).or_insert(Vec3::ZERO)+=unpack(v)}
    for v in &mut m.verts{
        let n=unpack(v);
        let mean=averages[&key(v)].normalize_or(n);
        if mean.dot(n)>0.02{v.normal=normal(mean.lerp(n,0.079).normalize_or(mean))}
    }
    let mut edges=BTreeMap::new();
    let mut half=|a:u32,b:u32|->Result<u32>{
        let edge=[a.min(b),a.max(b)];
        if let Some(i)=edges.get(&edge){return Ok(*i)}
        let (a,b)=(m.verts[a as usize],m.verts[b as usize]);
        let (p,q)=(position(&a),position(&b));
        let (na,nb)=(unpack(&a),unpack(&b));
        let u=(p+q)*0.5;
        let bend=(na*na.dot(p-u)+nb*nb.dot(q-u))*0.203;
        let mut v=a;
        v.pos=(u+bend.clamp_length_max(0.014)).to_array();
        v.normal=normal((na+nb).normalize_or(na));
        v.uv=std::array::from_fn(|i|((a.uv[i]as u32+b.uv[i]as u32+1)/2)as u16);
        let mut weights=[0f32;PALETTE];
        for endpoint in [a,b]{
            let [x,y,_,z]=endpoint.finish;
            for(j,k)in endpoint.tag.to_le_bytes().into_iter().zip([x,y,z,255-x-y-z]){weights[j as usize]+=k as f32;}
        }
        let (joints,mix)=packed(weights)?;
        v.tag=u32::from_le_bytes(joints);v.finish=[mix[0],mix[1],a.finish[2],mix[2]];
        let index=m.verts.len()as u32;m.verts.push(v);edges.insert(edge,index);Ok(index)
    };
    let mut dst=Vec::with_capacity(m.indices.len()*4);
    for t in m.indices.chunks_exact(3){
        let (a,b,c)=(t[0],t[1],t[2]);
        let (ab,bc,ac)=(half(a,b)?,half(b,c)?,half(c,a)?);
        dst.extend_from_slice(&[a,ab,ac,ab,b,bc,bc,c,ac,ac,ab,bc])
    }
    m.indices=dst;Ok(())
}
