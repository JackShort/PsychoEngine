//! Two WebGPU arrays, with independently resident mip levels per surface.
use art::material::{self,Layer,MAX_LAYERS,block::Format};
use wgpu as w;
mod retain;
mod detail;
mod link;
pub(crate) mod tiles;
pub(crate) use link::{link, link_rtt, link_virtual};
pub struct Materials{
    detail: detail::Detail,
    /// Virtual layers: tile cache, page table and feedback.
    pub tiles: tiles::Tiles,
    pub maps:[w::TextureView;2],
    pub settings:w::Buffer,
    pub parameters:[[f32;4];MAX_LAYERS],
    pub bytes:usize,
    pub inherited:Vec<[u32;3]>,
    /// Per slot, its relief map and height. See art::material::relief::link.
    pub links:[u32;MAX_LAYERS],
    textures:[w::Texture;2],
    format:Format,
    dim:u32,
    count:u32,
    names:std::collections::BTreeMap<String,(u32,[f32;3])>
}
/// Block format for this device. Only the feature the device was created
/// with counts, so a forced or absent format never reaches an upload.
fn device_format(device:&w::Device)->Format{
    let has=|f|device.features().contains(f);
    Format::select(has(w::Features::TEXTURE_COMPRESSION_BC),has(w::Features::TEXTURE_COMPRESSION_ASTC),has(w::Features::TEXTURE_COMPRESSION_ETC2))
}
fn texture_format(format:Format)->w::TextureFormat{
    match format{
        Format::Rgba8=>w::TextureFormat::Rgba8Unorm,
        Format::Bc7=>w::TextureFormat::Bc7RgbaUnorm,
        Format::Astc4x4=>w::TextureFormat::Astc{block:w::AstcBlock::B4x4,channel:w::AstcChannel::Unorm},
        Format::Etc2Rgba8=>w::TextureFormat::Etc2Rgba8Unorm,
    }
}
pub(super) fn write_mip(
    q:&w::Queue,
    texture:&w::Texture,
    mip_level:u32,
    y:u32,
    layer:u32,
    width:u32,
    height:u32,
    rgba:&[u8],
    format:Format,
){
    if let Some(encoded)=format.encode(rgba,width,height){
        let bx=width.div_ceil(4);
        let by=height.div_ceil(4);
        q.write_texture(
            w::TexelCopyTextureInfo{texture,mip_level,origin:w::Origin3d{x:0,y,z:layer},aspect:w::TextureAspect::All},
            &encoded,
            w::TexelCopyBufferLayout{offset:0,bytes_per_row:Some(bx*16),rows_per_image:Some(by)},
            w::Extent3d{width:width.max(4),height:height.max(4),depth_or_array_layers:1},
        );
    }else{
        q.write_texture(
            w::TexelCopyTextureInfo{texture,mip_level,origin:w::Origin3d{x:0,y,z:layer},aspect:w::TextureAspect::All},
            rgba,
            w::TexelCopyBufferLayout{offset:0,bytes_per_row:Some(width*4),rows_per_image:Some(height)},
            w::Extent3d{width,height,depth_or_array_layers:1},
        );
    }
}
impl Materials{
    pub fn new_with_virtual_budget(device:&w::Device,layers:&[Layer],compact:bool,virtual_budget:usize)->Result<Self,String>{
        let detail=detail::Detail::new(layers)?;
        let count=layers.iter().map(|f|f.slot.saturating_add(1)).max().unwrap_or(1);
        if count>MAX_LAYERS as u32{return Err("material layer capacity exceeded".into())}
        let dim:u32=if layers.is_empty(){1}else if compact{256}else{512};
        let slices=device.limits().max_texture_array_layers;
        if count>slices{return Err(format!("scene needs {count} material layers, device supports {slices}"))}
        if dim==512 {
            for (edge,pairs) in material::detail::DETAIL_EDGES.into_iter().zip(detail.layout.count) {
                if pairs*2>slices {
                    return Err(format!("{pairs} detail maps at {edge}px exceed the device limit of {} pairs. Use fewer maps at this size or the compact profile.",slices/2));
                }
            }
        }
        let format=if dim>=4{device_format(device)}else{Format::Rgba8};
        let levels=dim.ilog2()+1;
        let textures=std::array::from_fn(|i|device.create_texture(&w::TextureDescriptor{
            label:Some(if i==0{"surface RGB + opacity"}else{"normal roughness metal"}),
            size:w::Extent3d{width:dim,height:dim,depth_or_array_layers:count},mip_level_count:levels,sample_count:1,
            dimension:w::TextureDimension::D2,format:texture_format(format),usage:w::TextureUsages::TEXTURE_BINDING|w::TextureUsages::COPY_DST|w::TextureUsages::COPY_SRC,
            view_formats:&[],texture_binding_view_dimension:None}));
        let maps=std::array::from_fn(|i|textures[i].create_view(&w::TextureViewDescriptor{dimension:Some(w::TextureViewDimension::D2Array),..Default::default()}));
        let parameters=[[0f32;4];MAX_LAYERS];
        let settings=crate::gpu::upload(device,"surface residency",w::BufferUsages::UNIFORM|w::BufferUsages::COPY_DST,&parameters);
        let bytes=(0..levels).map(|m|{
            let s=(dim>>m).max(1);
            2*format.bytes(s,s)*count as usize
        }).sum::<usize>()+std::mem::size_of_val(&parameters);
        let names=layers.iter().map(|v|(v.id.clone(),(v.slot,v.average.unwrap_or([0.18;3])))).collect();
        let tiles=tiles::Tiles::new(device,layers,format,if dim==512{virtual_budget}else{0})?;
        let bytes=bytes+tiles.table_bytes();
        let mut links=[0;MAX_LAYERS];
        for layer in layers{
            // A second layer that is not loaded leaves the first uncovered.
            let loaded=|s:Option<u32>|s.filter(|s|*s<count);
            let layer=&material::Layer{layer:loaded(layer.layer),stretched:loaded(layer.stretched),compressed:loaded(layer.compressed),..layer.clone()};
            if layer.relief.is_some_and(|r|r<count){links[layer.slot as usize]=material::relief::link(layer)}
        }
        Ok(Self{maps,settings,parameters,textures,format,dim,count,bytes,names,detail,tiles,inherited:Vec::new(),links})
    }
    /// The slot of a level surface by its asset ID.
    pub fn slot(&self,id:&str)->Option<u32>{self.names.get(id).map(|v|v.0)}
    /// Tile IDs are resolved after allocating this level's material set.
    /// Zero means absent, 1..=MAX_LAYERS are the one-based slot numbers.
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
            let format=self.format;
            for texture in &self.textures{
                for level in first..=self.dim.ilog2(){
                    let n=self.dim>>level;
                    let (src,next)=data.split_at((n*n*4)as usize);
                    write_mip(q,texture,level,0,slot,n,n,src,format);
                    data=next;
                }
            }
            // The shader reads the eight semantic bits. A cutout's test
            // level above them only steers the mip filter.
            self.parameters[slot as usize]=[edge as f32,first as f32,(flags&255) as f32,self.dim as f32];
            q.write_buffer(&self.settings,0,bytemuck::cast_slice(&self.parameters));
            return Ok(())
        }
        let format=self.format;
        for layer in material::parse(stream)?{
            if layer.slot>=self.count||layer.edge>self.dim{return Err("material does not fit this profile".into())}
            if self.parameters[layer.slot as usize][0]>=layer.edge as f32{continue}
            let tile=layer.decode()?;
            let first=self.dim.ilog2()-tile.edge.ilog2();
            self.parameters[tile.slot as usize]=[tile.edge as f32,first as f32,(tile.flags&255) as f32,self.dim as f32];
            let slot=tile.slot;
            tile.levels(|n,color,response|{
                let level=self.dim.ilog2()-n.ilog2();
                for (tex,data) in self.textures.iter().zip([color,response]){
                    write_mip(q,tex,level,0,slot,n,n,data,format);
                }
            });
        }
        q.write_buffer(&self.settings,0,bytemuck::cast_slice(&self.parameters));Ok(())
    }
}
impl Materials{
    /// The texture pool: virtual tiles and the 1K and 2K arrays. The base
    /// arrays every material always has are counted apart.
    pub fn pool_report(&self,budgets:&crate::tier::RenderBudgets)->serde_json::Value{
        let (tiles,arrays)=(self.tiles.cache_bytes(),self.detail.bytes(self.format.compressed()));
        serde_json::json!({"limit":budgets.texture_pool,"used":tiles+arrays,"tiles":tiles,"arrays":arrays,
            "base":self.bytes.saturating_sub(tiles+arrays)})
    }
    /// Once a frame: take the newest tile feedback and upload what has
    /// arrived. True when the tile cache was just allocated.
    pub fn virtual_frame(&mut self,d:&w::Device,q:&w::Queue)->bool{
        let allocated=self.tiles.update(d,q);
        if allocated{self.bytes+=self.tiles.cache_bytes()}
        allocated
    }
    /// Pages the camera needs: slot, level, column, row and tile mask each.
    pub fn virtual_requests(&self)->Vec<u32>{self.tiles.requests()}
    /// A page prepared by `art::material::tiled::prepare` for this device.
    pub fn virtual_receive(&mut self,slot:u32,packet:&[u8])->Result<usize,String>{
        if !self.tiles.active(){return Err("this profile streams no virtual tiles".into())}
        self.tiles.receive(slot,packet)
    }
}
