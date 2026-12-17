//! Packed, portable actor interchange. Clips hold model-space rigid skin transforms.
//! IDs 0..15 stay available for procedural motion and equipment on every model.
use crate::{Quat,Vec3,Mesh,Vertex};
use bytemuck::Pod;
pub use world::visual::ensemble::{PALETTE,Key,ClipInfo,Info,Animation,LEVELS};
pub struct Outfit{
    pub body:Animation,
    pub lod:[Mesh;LEVELS]
}
impl Outfit{
    pub fn encode(&self)->Result<Vec<u8>,String>{
        let meta=serde_json::to_vec(&self.body.info).map_err(|e|e.to_string())?;
        let mut out=b"ACT1".to_vec();out.extend((meta.len()as u32).to_le_bytes());out.extend(meta);
        for clip in &self.body.clips{out.extend_from_slice(bytemuck::cast_slice(clip))}
        for mesh in &self.lod{
            out.extend_from_slice(bytemuck::cast_slice(&mesh.verts));
            out.extend_from_slice(bytemuck::cast_slice(&mesh.indices));
        }
        Ok(out)
    }
    pub fn decode(data:&[u8])->Result<Self,String>{
        if data.len()<8||&data[..4]!=b"ACT1"{return Err("invalid actor asset".into())}
        let max=u32::from_le_bytes(data[4..8].try_into().unwrap())as usize;
        let (text,mut data)=data[8..].split_at_checked(max).ok_or("truncated actor header")?;
        let info:Info=serde_json::from_slice(text).map_err(|e|e.to_string())?;
        let n=info.names.len();
        if !(1..=PALETTE).contains(&n)||info.rest.len()!=n||info.rest.iter().flatten().any(|v|!v.is_finite())||info.clips.len()>32{return Err("invalid actor rig".into())}
        fn read<T:Pod>(src:&mut &[u8],n:usize)->Result<Vec<T>,String>{
            let (bytes,rest)=src.split_at_checked(n*std::mem::size_of::<T>()).ok_or("truncated actor data")?;
            let mut items=vec![T::zeroed();n];
            bytemuck::cast_slice_mut::<T,u8>(&mut items).copy_from_slice(bytes);*src=rest;Ok(items)
        }
        let mut clips=vec![];
        for spec in &info.clips{
            if !(1..=1024).contains(&spec.samples)||!(0.01..=120.).contains(&spec.length){return Err("invalid animation length".into())}
            let keys=read::<Key>(&mut data,n*spec.samples)?;
            if keys.iter().any(|k|!Quat::from_array(k.rotation).is_normalized()||!Vec3::from_array(k.translation).is_finite()){return Err("invalid animation keys".into())}
            clips.push(keys)
        }
        let mut lod=std::array::from_fn(|_|Mesh::default());
        for i in 0..LEVELS{
            let nv=info.vertices[i];let ni=info.indices[i];
            if nv>120_000||ni>300_000||ni%3!=0||ni<3{return Err("actor geometry budget exceeded".into())}
            lod[i].verts=read::<Vertex>(&mut data,nv)?;
            lod[i].indices=read(&mut data,ni)?;
            if lod[i].indices.iter().any(|v|*v as usize>=nv)||lod[i].verts.iter().any(|v|v.pos.iter().any(|k|k.abs()>100.||!k.is_finite())||v.tag.to_le_bytes().iter().any(|j|*j as usize>=n)){
                return Err("invalid actor geometry".into())
            }
        }
        if !data.is_empty(){return Err("unexpected actor bytes".into())}
        Ok(Self{body:Animation{info,clips},lod})
    }
}
