//! Two WebGPU arrays, with independently resident mip levels per surface.
use art::material::{self,Layer,MAX_LAYERS,block::Format};
use crate::tier::RenderBudgets;
use wgpu as w;
mod retain;
pub(crate) mod custom;
mod detail;
mod link;
mod pool;
pub(crate) mod tiles;
pub(crate) use custom::CustomMaterials;
pub(crate) use link::{link, link_baked, link_rtt, link_virtual};
pub struct Materials{
    detail: detail::Detail,
    /// Virtual layers: tile cache, page table and feedback.
    pub tiles: tiles::Tiles,
    pub maps:[w::TextureView;2],
    pub settings:w::Buffer,
    detail_known:bool,
    pub parameters:Vec<[f32;4]>,
    pub bytes:usize,
    /// The base arrays and tables, which every profile always holds.
    fixed:usize,
    /// Bytes of the texture pool the 1K and 2K arrays may take.
    detail_limit:usize,
    /// A material fell back to smaller maps since the last look.
    changed:bool,
    pub inherited:Vec<[u32;3]>,
    /// Per slot, its 2-word relief/layer/wrinkle link. See art::material::relief::link.
    pub links:Vec<[u32;2]>,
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
/// `Format::encode`, with a large level split over the processor cores. A map
/// uploads on the thread that presents, which waits for this. Every block
/// stands alone, so strips of whole block rows join to the same bytes.
fn encode(format:Format,rgba:&[u8],width:u32,height:u32)->Option<Vec<u8>>{
    #[cfg(not(target_arch="wasm32"))]
    if format.compressed()&&height%4==0&&width*height>=256*256{
        let cores=std::thread::available_parallelism().map_or(1,|n|n.get()).min(8) as u32;
        let strip=(height/4).div_ceil(cores)*4;
        return std::thread::scope(|scope|{
            let parts:Vec<_>=rgba.chunks((width*4*strip) as usize)
                .map(|part|scope.spawn(move||format.encode(part,width,part.len() as u32/(width*4))))
                .collect();
            let mut out=Vec::with_capacity(format.bytes(width,height));
            for part in parts{out.extend(part.join().expect("block encoder")?)}
            Some(out)
        });
    }
    format.encode(rgba,width,height)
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
    if let Some(encoded)=encode(format,rgba,width,height){
        write_blocks(q,texture,mip_level,y,layer,width,height,&encoded);
    }else{
        q.write_texture(
            w::TexelCopyTextureInfo{texture,mip_level,origin:w::Origin3d{x:0,y,z:layer},aspect:w::TextureAspect::All},
            rgba,
            w::TexelCopyBufferLayout{offset:0,bytes_per_row:Some(width*4),rows_per_image:Some(height)},
            w::Extent3d{width,height,depth_or_array_layers:1},
        );
    }
}
/// The same for texels that a reading job already encoded.
pub(super) fn write_blocks(
    q:&w::Queue,
    texture:&w::Texture,
    mip_level:u32,
    y:u32,
    layer:u32,
    width:u32,
    height:u32,
    blocks:&[u8],
){
    q.write_texture(
        w::TexelCopyTextureInfo{texture,mip_level,origin:w::Origin3d{x:0,y,z:layer},aspect:w::TextureAspect::All},
        blocks,
        w::TexelCopyBufferLayout{offset:0,bytes_per_row:Some(width.div_ceil(4)*16),rows_per_image:Some(height.div_ceil(4))},
        w::Extent3d{width:width.max(4),height:height.max(4),depth_or_array_layers:1},
    );
}
/// Part of a prepared level, in the packet's format.
pub(super) fn write_prepared(q:&w::Queue,texture:&w::Texture,mip_level:u32,y:u32,layer:u32,width:u32,height:u32,data:&[u8],packet:Format,format:Format){
    if packet.compressed(){write_blocks(q,texture,mip_level,y,layer,width,height,data)}
    else{write_mip(q,texture,mip_level,y,layer,width,height,data,format)}
}
/// Whether this device's arrays take a packet of that format.
pub(super) fn accepts(packet:Format,format:Format)->Result<(),String>{
    if packet.compressed()&&packet!=format{return Err("material was prepared for another texture format".into())}
    Ok(())
}
/// How the texture pool divides between virtual tiles and the 1K and 2K
/// arrays. Neither gets more than the level's layers need. When both do not
/// fit, the arrays get what the tiles leave, but at least half.
fn shares(layers:&[Layer],layout:&material::detail::Layout,format:Format,budgets:&RenderBudgets)->[usize;2]{
    let tiles:u32=layers.iter().filter_map(|l|l.virtual_edge).map(material::tiled::total_tiles).sum();
    let side=f64::from(tiles).sqrt().ceil() as usize;
    let tiles=(side*side*2*material::tiled::tile_bytes(format)).min(budgets.virtual_cache_bytes);
    let arrays=detail::needed(layout,format.compressed());
    let pool=budgets.texture_pool;
    if tiles.saturating_add(arrays)<=pool{return [tiles,arrays]}
    let arrays=arrays.min(pool.saturating_sub(tiles).max(pool/2));
    [tiles.min(pool-arrays),arrays]
}
impl Materials{
    pub fn new(device:&w::Device,layers:&[Layer],compact:bool,budgets:&RenderBudgets)->Result<Box<Self>,String>{
        let count=layers.iter().map(|f|f.slot.saturating_add(1)).max().unwrap_or(1);
        if count>MAX_LAYERS as u32{return Err("material layer capacity exceeded".into())}
        let dim:u32=if layers.is_empty(){1}else if compact{256}else{512};
        let slices=device.limits().max_texture_array_layers;
        if count>slices{return Err(format!("scene needs {count} material layers, device supports {slices}"))}
        let format=if dim>=4{device_format(device)}else{Format::Rgba8};
        let layout=material::detail::Layout::new(layers)?;
        let [virtual_budget,detail_limit]=if dim==512{shares(layers,&layout,format,budgets)}else{[0,0]};
        let detail=detail::Detail::new(layers,format.compressed(),detail_limit,slices)?;
        let levels=dim.ilog2()+1;
        let textures=std::array::from_fn(|i|device.create_texture(&w::TextureDescriptor{
            label:Some(if i==0{"surface RGB + opacity"}else{"normal roughness metal"}),
            size:w::Extent3d{width:dim,height:dim,depth_or_array_layers:count},mip_level_count:levels,sample_count:1,
            dimension:w::TextureDimension::D2,format:texture_format(format),usage:w::TextureUsages::TEXTURE_BINDING|w::TextureUsages::COPY_DST|w::TextureUsages::COPY_SRC,
            view_formats:&[],texture_binding_view_dimension:None}));
        let maps=std::array::from_fn(|i|textures[i].create_view(&w::TextureViewDescriptor{dimension:Some(w::TextureViewDimension::D2Array),..Default::default()}));
        let parameters=vec![[0f32;4];MAX_LAYERS];
        let settings=crate::gpu::upload(device,"surface residency",w::BufferUsages::UNIFORM|w::BufferUsages::COPY_DST,&parameters);
        let bytes=(0..levels).map(|m|{
            let s=(dim>>m).max(1);
            2*format.bytes(s,s)*count as usize
        }).sum::<usize>()+parameters.len()*std::mem::size_of::<[f32;4]>();
        let names=layers.iter().map(|v|(v.id.clone(),(v.slot,v.average.unwrap_or([0.18;3])))).collect();
        let tiles=tiles::Tiles::new(device,layers,format,virtual_budget)?;
        let bytes=bytes+tiles.table_bytes();
        let mut links=vec![[0u32;2];MAX_LAYERS];
        for layer in layers{
            // A second layer that is not loaded leaves the first uncovered.
            let loaded=|s:Option<u32>|s.filter(|s|*s<count);
            let layer=&material::Layer{layer:loaded(layer.layer),stretched:loaded(layer.stretched),compressed:loaded(layer.compressed),..layer.clone()};
            if layer.relief.is_some_and(|r|r<count){links[layer.slot as usize]=material::relief::link(layer)}
        }
        Ok(Box::new(Self{maps,settings,parameters,textures,format,dim,count,bytes,fixed:bytes,detail_limit,detail_known:true,changed:false,names,detail,tiles,inherited:Vec::new(),links}))
    }
    /// The slot of a level surface by its asset ID.
    pub fn slot(&self,id:&str)->Option<u32>{self.names.get(id).map(|v|v.0)}
    /// Tile IDs are resolved after allocating this level's material set.
    /// Zero means absent, 1..=MAX_LAYERS are the one-based slot numbers.
    /// Terrain entries that name a `MaterialAsset` or `MaterialInstance`
    /// resolve their `base_surface` slot (or `0` when purely procedural).
    pub fn terrain(&self,frame:&mut crate::lighting::Frame,t:&world::Terrain,project:&world::Project)->Result<(),String>{
        let Some(looks)=&t.surfaces else{self.plain_ground(frame);return Ok(())};
        let resolve_surface=|id:&str|->Result<(u32,[f32;3]),String>{
            if let Some(&(s,avg))=self.names.get(id){
                return Ok((s+1,avg));
            }
            if let Some(resolved)=world::materials::resolve(project,id){
                if let Some(base)=resolved.base_surface{
                    if let Some(&(s,avg))=self.names.get(base){
                        return Ok((s+1,avg));
                    }
                    return Err(format!("Missing level surface {base}"));
                }
                let avg=resolved.color
                    .and_then(|hex|world::visual::parse_hex_color(hex).ok())
                    .unwrap_or([0.18;3]);
                return Ok((0,avg));
            }
            Err(format!("Missing level surface {id}"))
        };
        for (i,tile) in looks.tiles().into_iter().enumerate(){
            if let Some(tile)=tile{
                let (layer,avg)=resolve_surface(&tile.material)?;
                frame.ground_layers[i/4][i%4]=layer;
                frame.ground_rates[i/4][i%4]=tile.meters.recip();
                frame.ground_albedo[i]=art::Vec3::from_array(avg).extend(1.);
            }
        }
        for (i,c) in looks.cover.iter().take(3).enumerate(){
            let (layer,_)=resolve_surface(&c.material)?;
            frame.ground_layers[1][i+1]=layer;
        }
        Ok(())
    }
    /// The mean colour of ground without layers of its own, for the light it
    /// sends back. `shade_surface` in main.wgsl draws it from the textures in
    /// slots 0, 1 and 7 where a game has them, and from its colours otherwise.
    /// This is that mix with every noise at its mean of one half.
    fn plain_ground(&self,frame:&mut crate::lighting::Frame){
        use art::{Vec3,vec3};
        let mut path=frame.trail.truncate()*1.135;
        if frame.land.w>0.5{frame.land=vec3(0.279,0.375,0.071).extend(1.);path=vec3(0.534,0.368,0.185)}
        frame.ground_albedo[1]=path.extend(1.);
        let tile=|slot:u32|{
            let p=self.parameters.get(slot as usize)?;
            if p[0]<=0.||p[2]as u32&material::MODEL!=0{return None}
            self.names.values().find(|v|v.0==slot).map(|v|Vec3::from_array(v.1))
        };
        let (Some(meadow),Some(trail))=(tile(0),tile(1))else{return};
        let dry=tile(7).unwrap_or(meadow);
        let covered=art::landscape::smooth(0.19,0.815,0.5+0.48*dry.x);
        let tint=vec3(1.024,1.037,1.05).lerp(frame.land.truncate()*2.92,0.203);
        let broad=vec3(1.04,0.96,0.78)*1.19;
        frame.land=(meadow.lerp(dry,0.68*covered)*tint*broad).extend(frame.land.w);
        frame.ground_albedo[0]=(trail*vec3(0.69,0.734,0.61)).extend(0.83);
        frame.ground_albedo[1]=(trail*vec3(1.09,1.034,0.982)*broad).extend(1.);
    }
    /// Fill a slot with one colour.
    #[cfg(test)]
    pub(crate) fn paint(&mut self,q:&w::Queue,slot:u32,rgb:[u8;3]){
        for level in 0..=self.dim.ilog2(){
            let n=self.dim>>level;
            for (map,texel) in [[rgb[0],rgb[1],rgb[2],255],[128,128,200,0]].into_iter().enumerate(){
                write_mip(q,&self.textures[map],level,0,slot,n,n,&texel.repeat((n*n)as usize),self.format);
            }
        }
        *self.base_state(slot)=[self.dim as f32,0.,0.,self.dim as f32];
        self.publish(q);
    }
    pub fn install(&mut self,q:&w::Queue,stream:&[u8])->Result<(),String>{
        if material::is_prepared(stream){
            let packet=material::prepared(stream)?;
            let material::PreparedHeader{slot,edge,flags,..}=packet.head;
            accepts(packet.head.format,self.format)?;
            if slot>=self.count||edge>self.dim{return Err("tile exceeds material allocation".into())}
            if self.base_state(slot)[0]>=edge as f32{return Ok(())}
            let first=self.dim.ilog2()-edge.ilog2();
            packet.levels(|map,n,data|{
                let level=self.dim.ilog2()-n.ilog2();
                write_prepared(q,&self.textures[map as usize],level,0,slot,n,n,data,packet.head.format,self.format);
            });
            // The shader reads the eight semantic bits. A cutout's test
            // level above them only steers the mip filter.
            let dim=self.dim as f32;
            *self.base_state(slot)=[edge as f32,first as f32,(flags&255) as f32,dim];
            self.publish(q);
            return Ok(())
        }
        let format=self.format;
        for layer in material::parse(stream)?{
            if layer.slot>=self.count||layer.edge>self.dim{return Err("material does not fit this profile".into())}
            if self.base_state(layer.slot)[0]>=layer.edge as f32{continue}
            let tile=layer.decode()?;
            let first=self.dim.ilog2()-tile.edge.ilog2();
            let dim=self.dim as f32;
            *self.base_state(tile.slot)=[tile.edge as f32,first as f32,(tile.flags&255) as f32,dim];
            let slot=tile.slot;
            tile.levels(|n,color,response|{
                let level=self.dim.ilog2()-n.ilog2();
                for (tex,data) in self.textures.iter().zip([color,response]){
                    write_mip(q,tex,level,0,slot,n,n,data,format);
                }
            });
        }
        self.publish(q);Ok(())
    }
}
impl Materials{
    /// The texture pool: virtual tiles and the 1K and 2K arrays. The base
    /// arrays every material always has are counted apart.
    pub fn pool_report(&self,budgets:&RenderBudgets)->serde_json::Value{
        let (tiles,arrays)=(self.tiles.cache_bytes(),self.detail.bytes(self.format.compressed()));
        serde_json::json!({"limit":budgets.texture_pool,"used":tiles+arrays,"tiles":tiles,"arrays":arrays,"base":self.fixed,
            "evictions":self.tiles.evictions()+self.detail.evictions,
            "belowWanted":self.tiles.below()+self.detail_below()})
    }
    fn count_bytes(&mut self){
        self.bytes=self.fixed+self.tiles.cache_bytes()+self.detail.bytes(self.format.compressed());
    }
    /// Whether materials of this level have 1K or 2K maps.
    pub fn has_detail(&self)->bool{self.dim==512&&self.detail.layout.bytes>0}
    /// Whether the shaders in use know those maps. Others read every layer
    /// from the 512 array, by its own row.
    pub fn show_detail(&mut self,q:&w::Queue,known:bool){
        if std::mem::replace(&mut self.detail_known,known)!=known{self.publish(q);}
    }
    /// The rows as those shaders may read them.
    pub(crate) fn shown(&self)->Vec<[f32;4]>{
        (0..MAX_LAYERS).map(|i|if !self.detail_known&&self.parameters[i][0]>512.{self.detail.base[i]}else{self.parameters[i]}).collect()
    }
    /// Edge and first level of the 512 map that a layer has loaded, and its
    /// flags. `None` until it has one.
    pub(crate) fn base(&self,slot:u32)->Option<[f32;3]>{
        let row=self.parameters.get(slot as usize)?;
        let row=if row[0]>512.{&self.detail.base[slot as usize]}else{row};
        (row[0]>0.).then(||[row[0],row[1],row[2]])
    }
    fn publish(&self,q:&w::Queue){q.write_buffer(&self.settings,0,bytemuck::cast_slice(&self.shown()));}
    /// Whether a material lost its finer maps since the last call.
    pub fn take_changed(&mut self)->bool{std::mem::take(&mut self.changed)}
    /// Follow a pool that changed size. True for each of the tile cache and
    /// the arrays whose bindings must follow.
    pub fn resize(&mut self,d:&w::Device,q:&w::Queue,layers:&[Layer],budgets:&RenderBudgets)->[bool;2]{
        if self.dim!=512{return [false;2]}
        let [tiles,arrays]=shares(layers,&self.detail.layout,self.format,budgets);
        let out=[self.tiles.resize(d,q,tiles),self.resize_detail(d,q,arrays)];
        self.count_bytes();
        out
    }
    /// Start the tile cache over, as empty as after a load. True when the
    /// bindings must follow.
    pub fn empty_tiles(&mut self,d:&w::Device,layers:&[Layer])->Result<bool,String>{
        if !self.tiles.active(){return Ok(false)}
        self.tiles=self.tiles.afresh(d,layers)?;
        self.count_bytes();
        Ok(true)
    }
    /// Once a frame: take the newest tile feedback and upload what has
    /// arrived. True when the tile cache was just allocated.
    pub fn virtual_frame(&mut self,d:&w::Device,q:&w::Queue)->bool{
        let allocated=self.tiles.update(d,q);
        if allocated{self.count_bytes()}
        allocated
    }
    /// Feed per-layer CPU screen-coverage demand from visible translucent/blended
    /// surfaces so virtual 1K..8K alpha-blended textures stream sharp tiles even
    /// though transparent draws do not write to the opaque feedback attachment.
    pub(crate) fn note_translucent_demand(&mut self,scores:&[f32]){
        self.tiles.note_translucent_demand(scores);
    }
    /// Convenience variant taking all-layer demand scores and filtering to
    /// alpha-blended (`ALPHA && !CUTOUT`) virtual layers.
    #[allow(dead_code)]
    pub(crate) fn note_blended_demand(&mut self,scores:&[f32]){
        self.tiles.note_blended_demand(scores);
    }
    /// True when any visible translucent/alpha-blended virtual layer has CPU tile demand.
    #[allow(dead_code)]
    pub(crate) fn has_translucent_virtual_demand(&self)->bool{
        self.tiles.has_translucent_demand()
    }
    /// Merge translucent CPU demand with GPU feedback and return deduplicated
    /// virtual page requests.
    #[allow(dead_code)]
    pub(crate) fn virtual_requests_with_translucent(&mut self,scores:&[f32])->Vec<u32>{
        self.tiles.requests_with_translucent(scores)
    }
    /// Pages the camera needs: slot, level, column, row and tile mask each.
    pub fn virtual_requests(&self)->Vec<u32>{self.tiles.requests()}
    pub fn virtual_room(&self)->bool{self.tiles.room()}
    /// A page prepared by `art::material::tiled::prepare` for this device.
    pub fn virtual_receive(&mut self,slot:u32,packet:&[u8])->Result<usize,String>{
        if !self.tiles.active(){return Err("this profile streams no virtual tiles".into())}
        self.tiles.receive(slot,packet)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn a_level_split_over_cores_encodes_to_the_same_blocks(){
        for (width,height) in [(256,256),(512,508),(1024,512),(2048,36)]{
            let rgba:Vec<u8>=(0..width*height).flat_map(|i:u32|{
                let (x,y)=(i%width,i/width);
                [(x*y/7) as u8,(x^y) as u8,(i.wrapping_mul(2_654_435_761)>>24) as u8,if y%64<40{255}else{(x+y) as u8}]
            }).collect();
            for format in [Format::Bc7,Format::Astc4x4,Format::Etc2Rgba8]{
                assert!(encode(format,&rgba,width,height)==format.encode(&rgba,width,height),"{format:?} {width}x{height}");
            }
            assert!(encode(Format::Rgba8,&rgba,width,height).is_none());
        }
    }
}
