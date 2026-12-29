//! Material-preserving prototype cooker. A source can contribute several parts to
//! one two-level model. FBX and glTF buffers are read strictly within one archive.
use crate::fbx;
use engine::{error::Args,surfaces};
use art::{Mesh,VERTEX_BYTES,mat,Mat4,Vec3,Vec2,scene::{Page,Geometry}};
use anyhow::{Result,Context,ensure,bail};
use serde_json::{Value,json};
use std::{path::Path,collections::BTreeMap};
use gltf::{Gltf,accessor::{DataType,Dimensions}};

pub fn texture_domain(uv:impl Iterator<Item=Vec2>)->Result<(Vec2,u8)>{
    let (mut lo,mut hi)=(Vec2::splat(f32::MAX),Vec2::splat(f32::MIN));
    for p in uv{
        ensure!(p.is_finite(),"invalid texture coordinates");
        lo=lo.min(p);hi=hi.max(p);
    }
    let origin=(lo+Vec2::splat(0.00001)).floor();
    let tiles=(hi-origin-Vec2::splat(0.00001)).max_element().ceil().max(1.);
    ensure!(tiles<=255.,"texture span exceeds 255 repeats");
    Ok((origin,tiles as u8))
}
struct ArchiveModel<'a>{doc:gltf::Document,buffers:Vec<&'a[u8]>}
impl<'a> ArchiveModel<'a>{
    fn open(files:&'a BTreeMap<String,Vec<u8>>,file:&str)->Result<Self>{
        let bytes=files.get(file).context("missing glTF member")?;
        crate::model::pipeline::check_gltf(bytes)?;
        let raw=Gltf::from_slice(bytes)?;
        let doc=raw.document;
        ensure!(doc.nodes().len()<=65_536&&doc.meshes().len()<=65_536&&doc.accessors().len()<=262_144,"model metadata exceeds the cooker limits");
        let mut buffers=vec![];
        for b in doc.buffers(){
            let bytes=match b.source(){
                gltf::buffer::Source::Uri(x)=>{
                    let parent=Path::new(file).parent().unwrap_or(Path::new(""));
                    let path=parent.join(x);
                    files.get(path.to_str().context("invalid glTF buffer path")?).with_context(||format!("buffer {x} is missing from this archive"))?.as_slice()
                }
                gltf::buffer::Source::Bin=>{
                    let blob=raw.blob.as_ref().context("missing embedded buffer")?;
                    let offset=bytes.len().checked_sub(blob.len()).context("invalid GLB length")?;
                    ensure!(&bytes[offset..]==blob,"unsupported GLB extension chunks");
                    &bytes[offset..]
                }
            };
            ensure!(bytes.len()>=b.length(),"truncated glTF buffer");buffers.push(bytes);
        }
        for view in doc.views(){
            ensure!(view.offset().checked_add(view.length()).is_some_and(|t|t<=view.buffer().length()),"invalid glTF buffer view");
        }
        for a in doc.accessors(){
            let v=a.view().context("missing glTF view")?;let stride=v.stride().unwrap_or(a.size());
            ensure!(a.sparse().is_none()&&(a.size()..=252).contains(&stride)&&(1..=50_331_648).contains(&a.count())&&(a.count()-1).checked_mul(stride).and_then(|n|n.checked_add(a.size())).and_then(|n|a.offset().checked_add(n)).is_some_and(|t|t<=v.length()),"invalid accessor");
        }
        Ok(Self{doc,buffers})
    }
    fn part(&self,spec:&Value,xf:Mat4,slot:u8)->Result<Mesh>{
        let node=self.doc.nodes().nth(spec.int("node",0)?as usize).context("missing model node")?;
        let mesh=node.mesh().context("missing mesh under node")?;
        let mut out=Mesh::default();
        let xf=if spec.flag("raw"){xf}else{xf*Mat4::from_cols_array_2d(&node.transform().matrix())};
        ensure!(xf.determinant().abs()>1e-12,"degenerate transform");out.set(xf);
        for p in mesh.primitives(){
            use gltf::Semantic;
            if let Some(m)=spec["material"].as_u64(){if p.material().index()!=Some(m as usize){continue}}
            ensure!(p.mode()==gltf::mesh::Mode::Triangles,"only triangle mesh parts can be imported");
            for (sem,acc) in p.attributes(){
                let ok=match sem{
                    Semantic::Positions|Semantic::Normals=>acc.dimensions()==Dimensions::Vec3&&acc.data_type()==DataType::F32,
                    Semantic::TexCoords(0)=>acc.dimensions()==Dimensions::Vec2&&matches!(acc.data_type(),DataType::F32|DataType::U8|DataType::U16),
                    _=>true
                };ensure!(ok,"invalid glTF vertex format")
            }
            let r=p.reader(|b|self.buffers.get(b.index()).copied());
            let positions=r.read_positions().context("missing positions")?;
            let normals=r.read_normals().context("missing normals")?;
            let map=p.material().pbr_metallic_roughness().base_color_texture();
            let mut uv=r.read_tex_coords(0).context("missing UV0")?.into_f32().map(Vec2::from_array).collect::<Vec<_>>();
            if let Some(t)=map.as_ref().and_then(|m|m.texture_transform()){
                let scale=Vec2::from_array(t.scale());let offset=Vec2::from_array(t.offset());
                let rotate=glam::Mat2::from_angle(t.rotation());
                for point in &mut uv{*point=offset+rotate*(*point*scale)}
            }
            let (origin,tiles)=texture_domain(uv.iter().copied())?;
            let n=positions.len();ensure!(n==normals.len()&&n==uv.len()&&out.verts.len()+n<=16_777_216,"inconsistent or oversized model attributes");
            let first=out.verts.len()as u32;
            for ((pos,norm),tex) in positions.zip(normals).zip(uv){
                let pos=Vec3::from_array(pos);let norm=Vec3::from_array(norm);let tex=(tex-origin)/tiles as f32;
                ensure!(pos.is_finite()&&norm.is_finite()&&tex.is_finite(),"non-finite glTF data");
                out.bone(tiles).vert(pos,norm,mat(0xffffff,32+slot),tex);
            }
            let idx=r.read_indices().context("indexed model required")?.into_u32();
            ensure!(idx.len()%3==0&&out.indices.len()+idx.len()<=50_331_648,"invalid index count");
            for i in idx{ensure!((i as usize)<n,"index outside the primitive");out.indices.push(i+first)}
        }
        ensure!(!out.indices.is_empty(),"no matching mesh part");
        Ok(out)
    }
}
fn transform(spec:&Value)->Result<Mat4>{
    let triple=|key:&str,default:[f32;3]|->Result<Vec3>{
        let v=if let Some(v)=spec.get(key){serde_json::from_value(v.clone())?}else{default};
        let v=Vec3::from_array(v);
        ensure!(v.is_finite()&&v.abs().max_element()<=100_000.,"prototype transform out of range");
        Ok(v)
    };
    let m=art::trs(triple("position",[0.;3])?,triple("rotation",[0.;3])?,triple("scale",[1.;3])?);
    ensure!(m.determinant().abs()>1e-12,"zero scale in model");Ok(m)
}
fn simplify(m:&Mesh,triangles:usize)->Result<Mesh>{
    use meshopt::{VertexDataAdapter,SimplifyOptions as S};
    let adapter=VertexDataAdapter::new(bytemuck::cast_slice(&m.verts),VERTEX_BYTES,0)?;
    let mut attr=Vec::with_capacity(m.verts.len()*5);
    for v in &m.verts{
        attr.extend([v.normal[0]as f32/127.,v.normal[1]as f32/127.,v.normal[2]as f32/127.,
           v.uv[0]as f32/65535.,v.uv[1]as f32/65535.]);
    }
    let target=(triangles.max(1)*3).min(m.indices.len());
    let mut idx=if target==m.indices.len(){m.indices.clone()}else{
        art::simplify::simplify_with_attributes_and_locks(
            &m.indices,
            bytemuck::cast_slice(&m.verts),
            m.verts.len(),
            VERTEX_BYTES,
            &attr,
            &[0.005,0.005,0.005,0.058,0.058],
            &[],
            target,
            1.0,
            (S::Permissive|S::Regularize|S::Prune).bits(),
            None,
        )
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

/// Ordinary simplification collapses the discontinuous surfaces of leaf cards.
/// Sample whole quads, retain their atlas coordinates and adjust projected area.
fn foliage(m:&Mesh,triangles:usize,scale:f32)->Result<Mesh>{
    ensure!(m.indices.len()%6==0,"expected paired triangles for leaf cards");
    let leaves=m.indices.len()/6;
    let n=(triangles/2).clamp(1,leaves);
    let mut dst=Mesh::default();
    let center=Vec3::from_slice(&m.bounds()[..3]);
    for i in 0..n{
        let k=((i*leaves+leaves/2)/n).min(leaves-1);
        let indices=&m.indices[k*6..][..6];
        let mut corners=vec![];
        for &v in indices{if !corners.contains(&v){corners.push(v)}}
        ensure!(corners.len()==4,"expected independent quads");
        let p=corners.iter().map(|&i|Vec3::from_array(m.verts[i as usize].pos)).sum::<Vec3>()*0.25;
        let dir=(p-center).normalize_or(Vec3::Y);
        let color=(world::mix(k as u32+533)%256)as f32/255.;
        let light=(0.51+dir.y*0.21+color*0.22).clamp(0.26,1.);
        let base=dst.verts.len()as u32;
        for &i in &corners{
            let mut v=m.verts[i as usize];
            let old=Vec3::from_array(v.pos);
            let normal=Vec3::from_slice(&v.normal.map(|i|i as f32/127.)[..3]);
            let n=(normal*0.41+dir*0.56+Vec3::Y*0.523).normalize_or(Vec3::Y);
            v.pos=(p+(old-p)*scale).to_array();
            v.normal=[(n.x*127.)as i8,(n.y*127.)as i8,(n.z*127.)as i8,0];
            v.color=[(191.+63.*color)as u8,(213.+42.*color)as u8,(204.+39.*color)as u8,(255.*light)as u8];
            dst.verts.push(v)
        }
        for id in indices{dst.indices.push(base+corners.iter().position(|i|i==id).unwrap()as u32)}
    }
    Ok(dst)
}
fn make(files:&BTreeMap<String,Vec<u8>>,settings:&Value)->Result<[Mesh;2]>{
    let file=settings.text("file")?;
    let data=files.get(file).context("model file not found in archive")?;
    let fbx=if file.to_lowercase().ends_with(".fbx"){Some(fbx::load(data)?)}else{None};
    let gltf=if fbx.is_none(){Some(ArchiveModel::open(files,file)?)}else{None};
    let parts=settings["parts"].as_array().context("expected parts")?;
    ensure!((1..=4096).contains(&parts.len()),"expected one to 4096 model parts");
    let mut meshes=[Mesh::default(),Mesh::default()];
    for part in parts{
        let slot=part.int("slot",255)?;ensure!(slot<32,"material slot 0 to 31 required");
        let xf=transform(settings)?*transform(part)?;
        let src=if let Some(scene)=&fbx{fbx::part(scene,part,xf,slot as u8)?}
            else if let Some(gltf)=&gltf{gltf.part(part,xf,slot as u8)?}
            else{bail!("unknown model format")};
        let counts:[usize;2]=serde_json::from_value(part.get("triangles").cloned().unwrap_or_else(||json!([384,14000])))?;
        for (k,out) in meshes.iter_mut().enumerate(){
            let count=counts[k];if count==0{continue}
            let m=if part.flag("leaves"){
                let fraction=(src.indices.len()as f32/(3.*count as f32)).max(1.);
                let stretch=part["expand"][k].as_f64().map(|x|x as f32).unwrap_or_else(||fraction.powf(0.436));
                ensure!((0.1..=16.).contains(&stretch),"invalid foliage expansion");
                foliage(&src,count,stretch)?
            }else{simplify(&src,count)?};
            ensure!(m.verts.len()+out.verts.len()<=16_777_216&&out.indices.len()+m.indices.len()<=50_331_648,"prototype geometry budget exceeded");
            out.join(&m)
        }
    }
    ensure!(meshes.iter().all(|m|!m.indices.is_empty()),"the model must contain both coarse and fine geometry");Ok(meshes)
}
pub fn import(root:&Path,p:&mut world::Project,a:&Value)->Result<Value>{
    let (meta,raw)=surfaces::local_source(root,a.text("digest")?)?;
    let files=if raw.starts_with(b"PK"){surfaces::archive(&raw)?}else{BTreeMap::from([(meta.text("file")?.to_string(),raw)])};
    let mut settings=a["settings"].clone();
    let meshes=make(&files,&settings)?;
    let mut g=Geometry::default();
    for (i,m)in meshes.iter().enumerate(){g.add(m,i as u32,0,0,0)}
    let (page,data)=g.encode(0,"model",0);
    settings["page"]=json!(page);
    settings["importer"]=json!(1);
    let mut result=surfaces::stage(root,p,a.text("id")?,&meta,"prototype",&data,&settings,a)?;
    result["triangles"]=json!(meshes.iter().map(|m|m.indices.len()/3).collect::<Vec<_>>());
    Ok(result)
}
pub fn decode(bytes:&[u8],settings:&Value)->Result<[Mesh;2]>{
    let page:Page=serde_json::from_value(settings["page"].clone())?;
    let g=Geometry::decode(&page,bytes).map_err(anyhow::Error::msg)?;
    ensure!(g.clusters.len()==2,"expected two levels of geometry");
    let mut mesh=[Mesh::default(),Mesh::default()];
    for (c,m) in g.clusters.iter().zip(&mut mesh){
        let idx=&g.mesh.indices[c.coarse[0]as usize..][..c.coarse[1]as usize];
        let first=*idx.iter().min().context("empty model")?;
        let last=*idx.iter().max().context("empty model")?;
        m.verts.extend_from_slice(&g.mesh.verts[first as usize..=last as usize]);
        m.indices.extend(idx.iter().map(|v|v-first));
        ensure!(m.verts.iter().all(|v|(32..64).contains(&v.finish[2])&&v.pos.iter().all(|x|x.is_finite())),"invalid model geometry");
    }
    Ok(mesh)
}
#[cfg(test)]mod tests{
    use super::*;
    /// The gltf crate panics validating this, so it is refused first.
    #[test]fn archive_member_the_gltf_reader_would_panic_on_is_refused(){
        let doc=br#"{"asset":{"version":"2.0"},"meshes":[{"primitives":[{"attributes":{"POSITION":2}}]}]}"#;
        let files=BTreeMap::from([("a.gltf".to_string(),doc.to_vec())]);
        let found=format!("{:#}",make(&files,&json!({"file":"a.gltf"})).err().unwrap());
        assert!(found.contains("names POSITION accessor 2, which is missing"),"{found}");
    }
    #[test]fn prototype_transform_accepts_large_world_offsets(){
        let m=transform(&json!({"position":[25_000.,0.,-50_000.],"scale":[100.,100.,100.]})).unwrap();
        assert_eq!(m.w_axis.truncate().to_array(),[25_000.,0.,-50_000.]);
        assert!(transform(&json!({"position":[100_001.,0.,0.]})).is_err());
    }
}
