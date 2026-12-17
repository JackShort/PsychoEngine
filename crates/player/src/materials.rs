//! Two WebGPU arrays, with independently resident mip levels per surface.
use art::material::{self,Layer,MAX_LAYERS};
use wgpu as w;
mod retain;
mod detail;
mod link;
pub(crate) use link::link;
pub struct Materials{
    detail: detail::Detail,
    pub maps:[w::TextureView;2],
    pub settings:w::Buffer,
    pub parameters:[[f32;4];MAX_LAYERS],
    pub bytes:usize,
    pub inherited:Vec<[u32;3]>,
    textures:[w::Texture;2],
    dim:u32,
    count:u32,
    names:std::collections::BTreeMap<String,(u32,[f32;3])>
}
impl Materials{
    pub fn new(device:&w::Device,layers:&[Layer],compact:bool)->Result<Self,String>{
        let detail=detail::Detail::new(layers)?;
        let count=layers.iter().map(|f|f.slot.saturating_add(1)).max().unwrap_or(1);
        if count>MAX_LAYERS as u32{return Err("material layer capacity exceeded".into())}
        let dim:u32=if layers.is_empty(){1}else if compact{256}else{512};
        let levels=dim.ilog2()+1;
        let textures=std::array::from_fn(|i|device.create_texture(&w::TextureDescriptor{
            label:Some(if i==0{"surface RGB + opacity"}else{"normal roughness metal"}),
            size:w::Extent3d{width:dim,height:dim,depth_or_array_layers:count},mip_level_count:levels,sample_count:1,
            dimension:w::TextureDimension::D2,format:w::TextureFormat::Rgba8Unorm,usage:w::TextureUsages::TEXTURE_BINDING|w::TextureUsages::COPY_DST|w::TextureUsages::COPY_SRC,
            view_formats:&[],texture_binding_view_dimension:None}));
        let maps=std::array::from_fn(|i|textures[i].create_view(&w::TextureViewDescriptor{dimension:Some(w::TextureViewDimension::D2Array),..Default::default()}));
        let parameters=[[0f32;4];MAX_LAYERS];
        let settings=crate::gpu::upload(device,"surface residency",w::BufferUsages::UNIFORM|w::BufferUsages::COPY_DST,&parameters);
        let bytes=(0..levels).map(|m|8*(dim>>m).pow(2)*count).sum::<u32>()as usize+std::mem::size_of_val(&parameters);
        let names=layers.iter().map(|v|(v.id.clone(),(v.slot,v.average.unwrap_or([0.18;3])))).collect();
        Ok(Self{maps,settings,parameters,textures,dim,count,bytes,names,detail,inherited:Vec::new()})
    }
    /// Tile IDs are resolved after allocating this level's material set.
    /// Zero means absent, 1..128 are the one-based slot numbers.
    pub fn terrain(&self,frame:&mut crate::lighting::Frame,t:&world::Terrain)->Result<(),String>{
        let Some(looks)=&t.surfaces else{return Ok(())};
        let slot=|id:&str|self.names.get(id).map(|v|v.0+1).ok_or_else(||format!("Missing level surface {id}"));
        for (i,tile) in looks.tiles().into_iter().enumerate(){
            if let Some(tile)=tile{
                frame.ground_layers[i/4][i%4]=slot(&tile.material)?;
                frame.ground_rates[i/4][i%4]=tile.meters.recip();
                frame.ground_albedo[i]=art::Vec3::from_array(self.names[&tile.material].1).extend(1.);
            }
        }
        for (i,c) in looks.cover.iter().enumerate(){
            frame.ground_layers[1][i+1]=slot(&c.material)?;
        }
        Ok(())
    }
    /// This view exposes exactly one approved material layer. Resident mip 0
    /// moves as upgrade packets arrive, so sampling cannot address a blank mip.
    pub(crate) fn extension_view(&self,id:&str,response:bool)->Result<(w::TextureView,u32),String>{
        let (slot,_)=self.names.get(id).ok_or_else(||format!("missing plugin material {id}"))?;
        let layer=self.parameters[*slot as usize];
        let first=if layer[0]>0.{layer[1] as u32}else{self.dim.ilog2()};
        let (texture,slice)=self.location(*slot,response as usize);
        let view=texture.create_view(&w::TextureViewDescriptor{
            dimension:Some(w::TextureViewDimension::D2),base_array_layer:slice,array_layer_count:Some(1),
            base_mip_level:first,..Default::default()
        });
        Ok((view,first))
    }
    pub fn install(&mut self,q:&w::Queue,stream:&[u8])->Result<(),String>{
        if stream.starts_with(b"MLV1"){
            let (slot,edge,flags,mut data)=material::pyramid(stream)?;
            if slot>=self.count||edge>self.dim{return Err("tile exceeds material allocation".into())}
            if self.parameters[slot as usize][0]>=edge as f32{return Ok(())}
            let first=self.dim.ilog2()-edge.ilog2();
            for texture in &self.textures{
                for level in first..=self.dim.ilog2(){
                    let n=self.dim>>level;
                    let (src,next)=data.split_at((n*n*4)as usize);
                    q.write_texture(w::TexelCopyTextureInfo{texture,mip_level:level,origin:w::Origin3d{x:0,y:0,z:slot},aspect:w::TextureAspect::All},
                        src,w::TexelCopyBufferLayout{offset:0,bytes_per_row:Some(n*4),rows_per_image:Some(n)},
                        w::Extent3d{width:n,height:n,depth_or_array_layers:1});
                    data=next;
                }
            }
            self.parameters[slot as usize]=[edge as f32,first as f32,flags as f32,self.dim as f32];
            q.write_buffer(&self.settings,0,bytemuck::cast_slice(&self.parameters));
            return Ok(())
        }
        for layer in material::parse(stream)?{
            if layer.slot>=self.count||layer.edge>self.dim{return Err("material does not fit this profile".into())}
            if self.parameters[layer.slot as usize][0]>=layer.edge as f32{continue}
            let tile=layer.decode()?;
            let first=self.dim.ilog2()-tile.edge.ilog2();
            self.parameters[tile.slot as usize]=[tile.edge as f32,first as f32,tile.flags as f32,self.dim as f32];
            let slot=tile.slot;
            tile.levels(|n,color,response|{
                let level=self.dim.ilog2()-n.ilog2();
                for (tex,data) in self.textures.iter().zip([color,response]){
                    q.write_texture(w::TexelCopyTextureInfo{texture:tex,mip_level:level,origin:w::Origin3d{x:0,y:0,z:slot},aspect:w::TextureAspect::All},
                        data,w::TexelCopyBufferLayout{offset:0,bytes_per_row:Some(n*4),rows_per_image:Some(n)},
                        w::Extent3d{width:n,height:n,depth_or_array_layers:1});
                }
            });
        }
        q.write_buffer(&self.settings,0,bytemuck::cast_slice(&self.parameters));Ok(())
    }
}
