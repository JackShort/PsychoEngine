//! Portable material stream. Base color/coverage and tangent XY/roughness/metallic.
use serde::{Serialize,Deserialize};
/// Model slots occupy a byte. Leave space for no layer and four camera
/// targets. Virtual heights are packed in groups of four.
pub const MAX_LAYERS:usize=248;
pub const EDGES:[u32;3]=[64,256,512];
pub const ALPHA:u32=1;
pub const LEAVES:u32=2;
pub const FABRIC:u32=4;
pub const FUR:u32=8;
pub const ARMOUR:u32=16;
/// Auto-assigned map, never implicitly bound to terrain or costume roles.
pub const MODEL:u32=32;
/// Texture uses an opacity test. Blend layers keep mean opacity.
pub const CUTOUT:u32=64;
/// Bits 8 to 15 of a cutout's flags hold the alpha value its test passes at,
/// 1 to 255. Zero stands for 128, the half-opacity test every earlier stream
/// used, so those streams keep their bytes and their meaning.
pub const THRESHOLD_SHIFT:u32=8;
/// Flags for a cutout whose shader discards texels below `cutoff`, 0 to 1.
pub fn cutout(cutoff:f32)->u32{
    // The shader keeps a texel when alpha/255 >= cutoff.
    let level=(cutoff*255.).ceil().clamp(1.,255.) as u32;
    CUTOUT|if level==128{0}else{level<<THRESHOLD_SHIFT}
}
/// Alpha value a cutout's test passes at.
pub fn threshold(flags:u32)->u8{
    match (flags>>THRESHOLD_SHIFT)&255{0=>128,level=>level as u8}
}
/// Shader cutoff matching `threshold`.
pub fn cutoff(flags:u32)->f32{
    match threshold(flags){128=>0.5,level=>level as f32/255.}
}
/// Only a cutout may carry a threshold. Nothing lies above bit 15.
pub fn valid_flags(flags:u32)->bool{
    flags<=0xffff&&(flags>>THRESHOLD_SHIFT==0||flags&CUTOUT!=0)
}
/// Emissive channel carries baked diffuse indirect light (UV2 lightmap);
/// suppress redundant live diffuse probe GI on this surface to avoid double-lighting.
pub const LIGHTMAP:u32=128;
pub mod filter;
pub mod detail;
pub mod relief;
pub mod bc7;
pub mod astc;
pub mod etc2;
pub mod block;
pub mod tiled;
#[cfg(feature="cook")]
pub mod cutouts;
#[derive(Default,Debug,Serialize,Deserialize,Clone)]
pub struct Layer{
    /// Hash of the complete encoded quality stack before the level-local
    /// slot is assigned. Legacy manifests omit it and stream from scratch.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub digest:Option<String>,
    /// Optional streamed resolution beyond the default Standard tier.
    #[serde(default,rename="detailEdge",skip_serializing_if="Option::is_none")]
    pub detail_edge:Option<u32>,
    /// Source edge of a virtual material, cut into tiles above the 512 array.
    /// Standard streams them by camera demand. Earlier manifests omit it.
    #[serde(default,rename="virtualEdge",skip_serializing_if="Option::is_none")]
    pub virtual_edge:Option<u32>,
    /// Stream this layer as if it were already in the foreground. Set by an
    /// imported material's `loadEarly`. Earlier manifests omit it.
    #[serde(default,rename="loadEarly",skip_serializing_if="is_false")]
    pub load_early:bool,
    pub slot:u32,
    pub id:String,
    pub flags:u32,
    /// Linear, coverage-weighted albedo for named surface overrides. Imported
    /// model materials carry their means alongside the authored color factors.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub average:Option<[f32;3]>,
    /// Mean opacity of the smallest decoded tile. Used for aggregate light
    /// transport through masked meshes. Rasterization uses actual alpha.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub coverage:Option<f32>,
    /// Slot of this material's relief map: ambient occlusion, height, an
    /// anisotropy direction and strength, and a blend mask. See `relief`.
    #[serde(default,rename="reliefMap",skip_serializing_if="Option::is_none")]
    pub relief:Option<u32>,
    /// Metres from the lowest to the highest point of the relief map's height.
    #[serde(default,rename="heightM",skip_serializing_if="Option::is_none")]
    pub height:Option<f32>,
    /// Slot of a second layer laid over this one where the relief map's
    /// mask lets it, and how its edge follows the height and how sharp it
    /// is, each 0 to 1. See `relief`.
    #[serde(default,rename="layerMap",skip_serializing_if="Option::is_none")]
    pub layer:Option<u32>,
    #[serde(default,rename="layerEdge",skip_serializing_if="Option::is_none")]
    pub layer_edge:Option<[f32;2]>,
    /// Slots of skin's wrinkle maps, the face stretched and compressed,
    /// laid over it by the regions in its relief map. See `relief`.
    #[serde(default,rename="stretchedMap",skip_serializing_if="Option::is_none")]
    pub stretched:Option<u32>,
    #[serde(default,rename="compressedMap",skip_serializing_if="Option::is_none")]
    pub compressed:Option<u32>,
}
fn is_false(v:&bool)->bool{!v}
pub fn mean_coverage(rgba:&[u8])->f32{
    if rgba.len()<4{return 0.}
    let count=rgba.len()/4;
    let sum=rgba.chunks_exact(4).map(|p|u64::from(p[3])).sum::<u64>();
    (sum as f64/(count as f64*255.))as f32
}
/// Named high-detail surfaces need their cutouts and fine weave at startup.
/// Automatically assigned model maps may happen to occupy the same slot.
pub fn initial_edge(slot:u32,flags:u32)->u32{
    let priority=flags&(FUR|ARMOUR)!=0||matches!(slot,12|19..=22);
    if flags&MODEL==0&&priority{EDGES[1]}else{EDGES[0]}
}

/// Validate the complete base array before publishing any live replacement.
pub fn check_initial(layers:&[Layer],bytes:&[u8])->Result<(),String>{
    let mut seen=[false;MAX_LAYERS];
    let tiles=parse(bytes)?;
    if tiles.len()!=layers.len(){return Err("Missing base material tile".into())}
    for tile in tiles{
        if std::mem::replace(&mut seen[tile.slot as usize],true)
            || !layers.iter().any(|l|l.slot==tile.slot&&l.flags==tile.flags)
            || tile.edge!=initial_edge(tile.slot,tile.flags){
            return Err("Expected one matching base tile per material".into())
        }
    }
    Ok(())
}
pub struct Tile{pub slot:u32,pub edge:u32,pub flags:u32,pub color:Vec<u8>,pub response:Vec<u8>}
pub struct Encoded<'a>{pub slot:u32,pub edge:u32,pub flags:u32,pub base:&'a [u8],pub response:&'a [u8],pub extra:&'a [u8],pub bytes:&'a [u8]}
pub fn parse(mut bytes:&[u8])->Result<Vec<Encoded<'_>>,String>{
    let mut tiles=vec![];
    // Virtual pages follow every MAT1 tile. See `tiled::virtual_part`.
    while !bytes.is_empty()&&!bytes.starts_with(b"MVP1"){
        if tiles.len()>=MAX_LAYERS*(EDGES.len()+1){return Err("too many material tiles".into())}
        let all=bytes;
        let mut take=|n:usize|->Result<&[u8],String>{
            let (field,rest)=bytes.split_at_checked(n).ok_or("truncated material tile")?;
            bytes=rest;Ok(field)
        };
        let header=take(28)?;
        if &header[..4]!=b"MAT1"{return Err("invalid material header".into())}
        let field=|i:usize|u32::from_le_bytes(header[i*4..i*4+4].try_into().unwrap());
        let slot=field(1);let edge=field(2);let flags=field(3);
        if slot>=MAX_LAYERS as u32||!(EDGES.contains(&edge)||detail::DETAIL_EDGES.contains(&edge))||!valid_flags(flags){return Err("unsupported material stream".into())}
        let base=take(field(4)as usize)?;let response=take(field(5)as usize)?;let extra=take(field(6)as usize)?;
        tiles.push(Encoded{slot,edge,flags,base,response,extra,bytes:&all[..all.len()-bytes.len()]});
    }
    Ok(tiles)
}
fn jpeg(bytes:&[u8],n:u32)->Result<Vec<u8>,String>{
    let mut decoder=zune_jpeg::JpegDecoder::new(zune_core::bytestream::ZCursor::new(bytes));
    decoder.decode_headers().map_err(|e|e.to_string())?;
    if decoder.dimensions()!=Some((n as usize,n as usize)){return Err("texture dimensions do not match the material".into())}
    let data=decoder.decode().map_err(|e|e.to_string())?;
    if data.len()!=n as usize*n as usize*3{return Err("expected RGB material map".into())}
    Ok(data)
}
impl Encoded<'_>{
    pub fn decode(&self)->Result<Tile,String>{
        let n=(self.edge*self.edge)as usize;
        let rgb=jpeg(self.base,self.edge)?;
        let nrm=jpeg(self.response,self.edge)?;
        let extra=miniz_oxide::inflate::decompress_to_vec_with_limit(self.extra,2*n).map_err(|_|"invalid material opacity stream")?;
        if extra.len()!=n*2{return Err("invalid material parameters".into())}
        let mut color=Vec::with_capacity(4*n);let mut response=Vec::with_capacity(4*n);
        for i in 0..n{
            color.extend_from_slice(&rgb[3*i..3*i+3]);color.push(extra[2*i]);
            response.extend_from_slice(&nrm[3*i..3*i+3]);response.push(extra[2*i+1]);
        }
        Ok(Tile{slot:self.slot,edge:self.edge,flags:self.flags,color,response})
    }
}
/// Generate the remaining mip chain in place. No canvas conversion, color profile
/// or browser-specific lossy compression is involved during an upload.
pub fn downsample(data:&mut Vec<u8>,n:usize,linearize:bool){
    let dst=n/2;
    for y in 0..dst{for x in 0..dst{
        let base=(y*2*n+x*2)*4;
        for c in 0..4{
            let [a,b,d,e]=[base,base+4,base+n*4,base+n*4+4].map(|p|data[p+c]as u32);
            let value=if linearize&&c<3{((a*a+b*b+d*d+e*e+2)/4).isqrt()}else{(a+b+d+e+2)/4};
            data[(y*dst+x)*4+c]=value as u8;
        }
    }}
    data.truncate(dst*dst*4);
}
/// Local worker transfer with explicit format, byte counts and a complete mip pyramid.
/// This representation is never sent over the wire.
pub fn prepare(raw:&[u8])->Result<Vec<u8>,String>{
    let layers=parse(raw)?;
    if layers.len()!=1{return Err("expected one streamed tile".into())}
    let tile=layers[0].decode()?;
    let mut out=Vec::with_capacity(16+11*tile.edge.pow(2)as usize);
    out.extend_from_slice(b"MLV1");
    for i in [tile.slot,tile.edge,tile.flags]{out.extend_from_slice(&i.to_le_bytes())}
    let total=(0..=tile.edge.ilog2()).map(|i|4*(tile.edge>>i).pow(2)as usize).sum::<usize>();
    out.resize(16+total*2,0);
    let mut offset=16;
    tile.levels(|_,color,response|{
        let end=offset+color.len();
        out[offset..end].copy_from_slice(color);
        out[offset+total..end+total].copy_from_slice(response);
        offset=end;
    });
    Ok(out)
}
/// The same packet without the levels finer than `edge`, for a texture pool
/// that has no room for the whole of it.
pub fn prepare_at(raw:&[u8],edge:u32)->Result<Vec<u8>,String>{
    let full=prepare(raw)?;
    let (slot,own,flags,data)=pyramid(&full)?;
    if edge>=own{return Ok(full)}
    if !detail::DETAIL_EDGES.contains(&edge){return Err("expected 1024 or 2048 material detail".into())}
    let bytes=|n:u32|(0..=n.ilog2()).map(|i|4*((n>>i) as usize).pow(2)).sum::<usize>();
    let (total,kept)=(bytes(own),bytes(edge));
    let mut out=Vec::with_capacity(16+2*kept);
    out.extend_from_slice(b"MLV1");
    for i in [slot,edge,flags]{out.extend_from_slice(&i.to_le_bytes())}
    for map in 0..2{out.extend_from_slice(&data[(map+1)*total-kept..(map+1)*total])}
    Ok(out)
}
pub fn pyramid(raw:&[u8])->Result<(u32,u32,u32,&[u8]),String>{
    let (slot,edge,flags)=pyramid_header(raw,raw.len())?;
    Ok((slot,edge,flags,&raw[16..]))
}
/// The upload worker can validate a complete JS-owned packet without
/// copying its entire payload into the presentation instance of Wasm.
pub fn pyramid_header(raw:&[u8],bytes:usize)->Result<(u32,u32,u32),String>{
    if raw.len()<16||&raw[..4]!=b"MLV1"{return Err("invalid material upload".into())}
    let part=|i:usize|u32::from_le_bytes(raw[i*4..(i+1)*4].try_into().unwrap());
    let (slot,edge,flags)=(part(1),part(2),part(3));
    if slot>=MAX_LAYERS as u32||!(EDGES.contains(&edge)||detail::DETAIL_EDGES.contains(&edge))||!valid_flags(flags){return Err("invalid material details".into())}
    let len=(0..=edge.ilog2()).map(|i|8*(edge>>i).pow(2)).sum::<u32>();
    if bytes!=16+len as usize{return Err("bad texture pyramid size".into())}
    Ok((slot,edge,flags))
}
