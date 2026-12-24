//! In-memory FBX adapter. No source path, external textures or scene code are opened.
 use anyhow::{Result,ensure};
 use serde_json::{json,Value};
 use glam::{Mat4,Vec3,vec3};
 use ufbx as f;
 fn limits()->f::AllocatorOpts{f::AllocatorOpts{memory_limit:2usize.saturating_mul(1024*1024*1024),allocation_limit:16_000_000,..Default::default()}}
 pub fn load(bytes:&[u8])->Result<f::SceneRoot>{crate::model::pipeline::with_room(||load_here(bytes))}
 fn load_here(bytes:&[u8])->Result<f::SceneRoot>{
    let opts=f::LoadOpts{
        target_axes:f::axes_right_handed_y_up(),target_unit_meters:1.,ignore_embedded:true,load_external_files:false,
        ignore_missing_external_files:true,generate_missing_normals:true,normalize_normals:true,clean_skin_weights:true,
        node_depth_limit:512,temp_allocator:limits(),result_allocator:limits(),file_format:f::FileFormat::Fbx,
        ..Default::default()
    };
    let scene=f::load_memory(bytes,opts).map_err(|e|anyhow::anyhow!("FBX load failed {e:?}"))?;
    ensure!(scene.nodes.len()<=65_536&&scene.meshes.len()<=65_536&&scene.skin_clusters.len()<=65_536,"FBX scene hierarchy too large");
    ensure!(scene.meshes.iter().map(|m|m.num_triangles).sum::<usize>()<=100_000_000,"FBX triangle limit exceeded");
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
use art::{Mesh,vec2,mat};
use engine::error::Args;
use std::collections::BTreeMap;
use anyhow::Context;
fn mesh(source:&f::Mesh,xf:Mat4,slot:u8,omit:&[[u32;2]])->Result<Mesh>{
    ensure!(source.max_face_triangles<=65536,"FBX face triangulation exceeds safety bound");
    ensure!(source.vertex_uv.exists&&source.vertex_normal.exists&&xf.determinant().abs()>1e-14,"expected nondegenerate geometry with normals and UV0");
    // Legacy prototype vertices pack the fixed surface slot into Vertex::finish[2] (u8)
    // in the shader ABI range 32..64 (`32 + slot`); modern FBX imports via `model/fbx_scene.rs`
    // support all `art::material::MAX_LAYERS` slots.
    ensure!(slot<32,"invalid material slot");
    let normal=xf.inverse().transpose();
    let mut m=Mesh::default();
    let (origin,tiles)=crate::prototype::texture_domain(source.vertex_uv.values.iter().map(|v|vec2(v.x as f32,1.-v.y as f32)))?;
    m.bone(tiles);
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
                dedup.insert(key,idx);
                m.indices.push(idx)
            }
        }
    }
    ensure!(!m.indices.is_empty(),"empty FBX mesh");
    Ok(m)
}
pub fn part(scene:&f::Scene,spec:&Value,xf:Mat4,slot:u8)->Result<Mesh>{
    let index=spec.int("node",0)?as usize;
    let n=scene.nodes.get(index).context("missing FBX node")?;
    let m=n.mesh.as_ref().context("not a mesh node")?;
    mesh(m,xf*matrix(n.geometry_to_world),slot,&[])
}
