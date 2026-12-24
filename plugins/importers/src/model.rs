//! Static glTF 2.0 and GLB cooking. No filesystem or URI resolution in the importer.
use engine::{image::Image,error::Args};
use anyhow::{Result,ensure,bail,Context};
use base64::{engine::general_purpose::STANDARD,Engine};
use glam::{Mat4,Vec2,Vec3};
use serde_json::Value;
use std::collections::BTreeSet;
use art::{Mesh,IMPORTED,mat};
use gltf::{Gltf,Node,Primitive,accessor::{DataType,Dimensions}};

const VERTEX_LIMIT:usize=16_777_216;
const INDEX_LIMIT:usize=50_331_648;
pub fn color(c:Vec3)->u32{
    let c=c.clamp(Vec3::ZERO,Vec3::ONE).map(f32::sqrt)*255.;
    ((c.x.round()as u32)<<16)|((c.y.round()as u32)<<8)|(c.z.round()as u32)
}
fn data(s:&str)->Result<Vec<u8>>{
    let (prefix,embedded)=s.split_once(',').context("external resources are not supported. Embed all buffers and images")?;
    ensure!(matches!(prefix,"data:application/octet-stream;base64"|"data:application/gltf-buffer;base64"|"data:image/png;base64"),"unsupported data URI");
    Ok(STANDARD.decode(embedded)?)
}
struct Context3d{
    buffers:Vec<Vec<u8>>,
    maps:Vec<Image>,
    seen:BTreeSet<usize>,
    mesh:Mesh,
}
fn unpack(model:Gltf)->Result<(gltf::Document,Context3d)>{
    let mut buffers=vec![];let mut bin=model.blob;let doc=model.document;
    ensure!(doc.nodes().len()<=65_536&&doc.meshes().len()<=65_536&&doc.images().len()<=4096&&doc.accessors().len()<=262_144,"model exceeds import limits");
    ensure!(doc.animations().next().is_none()&&doc.skins().next().is_none(),"a static prop cannot carry animation or a skeleton. Bake its pose first");
    for b in doc.buffers(){
        let raw=match b.source(){
            gltf::buffer::Source::Bin=>bin.take().context("missing GLB binary buffer")?,
            gltf::buffer::Source::Uri(uri)=>data(uri)?
        };
        ensure!(raw.len()>=b.length()&&raw.len()<=b.length().saturating_add(3),"buffer length mismatch");
        buffers.push(raw);
    }
    for v in doc.views(){
        let b=v.buffer();
        ensure!(v.offset().checked_add(v.length()).is_some_and(|x|x<=b.length()),"buffer view exceeds source");
    }
    for acc in doc.accessors(){
        ensure!(acc.sparse().is_none(),"sparse accessors require expansion before import");
        let view=acc.view().context("missing data view")?;
        let stride=view.stride().unwrap_or(acc.size());
        ensure!((acc.size()..=252).contains(&stride)&&(1..=INDEX_LIMIT).contains(&acc.count()),"invalid vertex stride or count");
        ensure!((acc.count()-1).checked_mul(stride).and_then(|n|n.checked_add(acc.size())).and_then(|n|acc.offset().checked_add(n)).is_some_and(|end|end<=view.length()),"accessor exceeds its view");
    }
    let mut maps=vec![];let mut pixels:u64=0;
    for img in doc.images(){
        let decoded=match img.source(){
            gltf::image::Source::View{view,mime_type}=>{
                ensure!(mime_type=="image/png","only PNG maps are supported for static props");
                Image::decode(&buffers[view.buffer().index()][view.offset()..view.offset()+view.length()])?
            }
            gltf::image::Source::Uri{uri,..}=>Image::decode(&data(uri)?)?,
        };
        pixels=pixels.saturating_add(decoded.pixels.len()as u64);ensure!(pixels<=1_073_741_824,"sum of texture pixels exceeds import budget");
        maps.push(decoded);
    }
    Ok((doc,Context3d{buffers,maps,mesh:Mesh::default(),seen:BTreeSet::new()}))
}
impl Context3d{
    fn node(&mut self,n:Node,parent:Mat4,depth:usize)->Result<()>{
        ensure!(depth<256&&self.seen.insert(n.index()),"duplicate, cyclic or too-deep glTF node");
        let world=parent*Mat4::from_cols_array_2d(&n.transform().matrix());
        ensure!(world.is_finite()&&world.determinant().is_finite()&&world.determinant().abs()>1e-12,"noninvertible node transform");
        if let Some(mesh)=n.mesh(){
            self.mesh.set(world);
            for primitive in mesh.primitives(){self.primitive(primitive,world.determinant()<0.)?}
        }
        for child in n.children(){self.node(child,world,depth+1)?}
        Ok(())
    }
    fn primitive(&mut self,p:Primitive,reverse:bool)->Result<()>{
        use gltf::Semantic;
        ensure!(p.mode()==gltf::mesh::Mode::Triangles&&p.morph_targets().next().is_none(),"only fixed triangle primitives are supported");
        let position=p.get(&Semantic::Positions).context("position data missing")?;
        let n=position.count();
        ensure!(n+self.mesh.verts.len()<=VERTEX_LIMIT,"model vertex budget exceeded");
        for (sem,acc) in p.attributes(){
            ensure!(acc.count()==n,"attribute count mismatch");
            let allowed=match sem{
                Semantic::Positions|Semantic::Normals=>acc.data_type()==DataType::F32&&acc.dimensions()==Dimensions::Vec3,
                Semantic::Colors(0)=>matches!(acc.data_type(),DataType::U8|DataType::U16|DataType::F32)&&matches!(acc.dimensions(),Dimensions::Vec3|Dimensions::Vec4),
                Semantic::TexCoords(0)=>matches!(acc.data_type(),DataType::U8|DataType::U16|DataType::F32)&&acc.dimensions()==Dimensions::Vec2,
                _=>true
            };
            ensure!(allowed,"unsupported attribute layout");
        }
        if let Some(a)=p.indices(){
            ensure!(matches!(a.data_type(),DataType::U8|DataType::U16|DataType::U32)&&a.dimensions()==Dimensions::Scalar,"invalid triangle index type");
        }
        let read=p.reader(|b|self.buffers.get(b.index()).map(Vec::as_slice));
        let verts:Vec<_>=read.read_positions().context("missing positions")?.map(Vec3::from_array).collect();
        let mut indices=if p.indices().is_some(){read.read_indices().context("invalid index data")?.into_u32().collect::<Vec<u32>>()}else{(0..n as u32).collect()};
        ensure!(indices.len()%3==0&&indices.len()+self.mesh.indices.len()<=INDEX_LIMIT&&indices.iter().all(|i|(*i as usize)<n),"invalid index count or range");
        let mut normals:Vec<Vec3>=if let Some(ns)=read.read_normals(){ns.map(Vec3::from_array).collect()}else{
            let mut ns=vec![Vec3::ZERO;n];
            for tri in indices.chunks_exact(3){
                let a=tri[0]as usize;let b=tri[1]as usize;let c=tri[2]as usize;
                let normal=(verts[b]-verts[a]).cross(verts[c]-verts[a]);
                for i in [a,b,c]{ns[i]+=normal}
            }
            ns
        };
        if reverse{for tri in indices.chunks_exact_mut(3){tri.swap(1,2)}}
        let uvs=read.read_tex_coords(0).map(|v|v.into_f32().map(Vec2::from_array).collect::<Vec<_>>());
        let colors=read.read_colors(0).map(|v|v.into_rgb_f32().map(Vec3::from_array).collect::<Vec<_>>());
        let material=p.material();
        ensure!(material.alpha_mode()==gltf::material::AlphaMode::Opaque,"static scenery currently requires opaque surfaces");
        let pbr=material.pbr_metallic_roughness();
        let [r,g,b,_]=pbr.base_color_factor();let base=Vec3::new(r,g,b);
        let map=if let Some(tex)=pbr.base_color_texture(){
            ensure!(tex.tex_coord()==0&&uvs.is_some(),"base color map requires UV set zero");
            Some(self.maps.get(tex.texture().source().index()).context("missing texture")?)
        }else{None};
        let start=self.mesh.verts.len()as u32;
        for (i,v) in verts.into_iter().enumerate(){
            let uv=uvs.as_ref().map_or(Vec2::ZERO,|a|a[i]);
            let col=base*colors.as_ref().map_or(Vec3::ONE,|a|a[i])*map.map_or(Vec3::ONE,|image|image.linear(uv));
            ensure!(v.is_finite()&&uv.is_finite()&&normals[i].is_finite()&&col.is_finite(),"nonfinite vertex data");
            if normals[i].length_squared()<1e-14{normals[i]=Vec3::Y}
            let surf=mat(color(col),IMPORTED).finish(pbr.roughness_factor(),pbr.metallic_factor());
            self.mesh.vert(v,normals[i],surf,uv);
        }
        self.mesh.indices.extend(indices.into_iter().map(|i|i+start));
        Ok(())
    }
}
pub fn parse(bytes:&[u8],settings:&Value)->Result<Mesh>{pipeline::with_room(||parse_here(bytes,settings))}
fn parse_here(bytes:&[u8],settings:&Value)->Result<Mesh>{
    pipeline::check_gltf(bytes)?;
    let model=Gltf::from_slice(bytes)?;
    let (document,mut ctx)=unpack(model)?;
    let scene=document.default_scene().or_else(||document.scenes().next()).context("a glTF scene is required")?;
    let scale=settings["metresPerUnit"].as_f64().unwrap_or(1.)as f32;
    ensure!((0.0001..=100.).contains(&scale),"invalid unit scale");
    let root=Mat4::from_scale(Vec3::splat(scale))*match settings.opt("up").unwrap_or("Y"){
        "Y"=>Mat4::IDENTITY,"Z"=>Mat4::from_rotation_x(-std::f32::consts::FRAC_PI_2),_=>bail!("up axis must be Y or Z")
    };
    for n in scene.nodes(){ctx.node(n,root,0)?}
    let mesh=ctx.mesh;
    ensure!(!mesh.indices.is_empty()&&mesh.verts.iter().flat_map(|v|v.pos).all(|v|v.is_finite()&&v.abs()<=100_000.),"empty or out of range mesh");
    Ok(mesh)
}
pub(crate) mod clusters;
pub mod pipeline;

#[cfg(test)]
mod legacy_cap_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn legacy_gltf_accepts_deep_node_hierarchies_above_32() {
        // 48-deep node chain ending in a single triangle (previously refused at depth >= 32).
        let positions: [[f32; 3]; 3] = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]];
        let raw = bytemuck::cast_slice(&positions);
        let uri = format!("data:application/octet-stream;base64,{}", STANDARD.encode(raw));
        let depth = 48usize;
        let nodes: Vec<Value> = (0..depth)
            .map(|i| {
                if i + 1 < depth {
                    json!({"children": [i + 1]})
                } else {
                    json!({"mesh": 0})
                }
            })
            .collect();
        let doc = json!({
            "asset": {"version": "2.0"},
            "scene": 0,
            "scenes": [{"nodes": [0]}],
            "nodes": nodes,
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
            "accessors": [{
                "bufferView": 0,
                "componentType": 5126,
                "count": 3,
                "type": "VEC3",
                "min": [0, 0, 0],
                "max": [1, 1, 0]
            }],
            "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": raw.len()}],
            "buffers": [{"uri": uri, "byteLength": raw.len()}]
        });
        let bytes = serde_json::to_vec(&doc).unwrap();
        let mesh = parse(&bytes, &json!({})).expect("48-deep hierarchy should parse");
        assert_eq!(mesh.verts.len(), 3);
        assert_eq!(mesh.indices.len(), 3);
    }
}
