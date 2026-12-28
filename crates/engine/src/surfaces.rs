//! Offline PBR cooker. All color conversion and resizing is performed on local data.
use anyhow::{Result,ensure,Context,bail};
use serde_json::{Value,json};
use std::{io::{Read,Cursor},collections::{BTreeMap,BTreeSet},path::Path,fs};
use image::{RgbaImage,ImageReader,imageops::FilterType,codecs::jpeg::JpegEncoder};
use art::material::{self,Layer};
use crate::{assets,provenance as fab,error::{Args,id},project};
use world::{Project,Asset};
pub(crate) mod leaf_clusters;

/// Exact integer accumulation is stable even on large uniform tiles. Weight
/// albedo by coverage so invisible texels never tint indirect lighting.
pub fn average(pixels: &[u8], coverage: bool) -> [f32; 3] {
    let mut total = 0u64;
    let mut rgb = [0u64; 3];
    for p in pixels.chunks_exact(4) {
        let alpha = if coverage { u64::from(p[3]) } else { 1 };
        for (channel, &c) in rgb.iter_mut().zip(p) {
            *channel += u64::from(c).pow(2) * alpha;
        }
        total += alpha;
    }
    rgb.map(|value| value as f32 / (total.max(1) * 255 * 255) as f32)
}

/// Only these data types can be read. Nothing is extracted to the filesystem.
pub fn archive(raw:&[u8])->Result<BTreeMap<String,Vec<u8>>>{
    let mut zip=zip::ZipArchive::new(Cursor::new(raw))?;
    ensure!(zip.len()<=65_536,"too many files in source archive");
    let mut total=0u64;let mut files=BTreeMap::new();
    for i in 0..zip.len(){
        let mut f=zip.by_index(i)?;
        let path=f.enclosed_name().context("invalid member path")?;
        ensure!(!f.is_symlink()&&f.name().len()<=512,"invalid archive member");
        if f.is_dir(){continue}
        let ext=path.extension().and_then(|k|k.to_str()).unwrap_or("").to_ascii_lowercase();
        if !["png","jpg","jpeg","tga","webp","ktx2","bin","gltf","glb","fbx","obj","mtl","usd","usda","usdc"].contains(&ext.as_str()){continue}
        total=total.saturating_add(f.size());ensure!(f.size()<=4*1024*1024*1024&&total<=8*1024*1024*1024,"archive expansion budget exceeded");
        let name=f.name().to_string();let size=f.size();let mut b=Vec::with_capacity(size as usize);
        f.by_ref().take(size+1).read_to_end(&mut b)?;
        ensure!(b.len()as u64==size,"archive member changed size");
        ensure!(files.insert(name,b).is_none(),"duplicate archive member");
    }
    Ok(files)
}
pub fn rgba(b:&[u8])->Result<RgbaImage>{
    if crate::importers::is_ktx(b){return crate::importers::decode_ktx_rgba(b)}
    let mut reader=ImageReader::new(Cursor::new(b)).with_guessed_format()?;
    // An embedded or archived TGA can lack both a magic prefix and footer.
    // Restrict the fallback to plausible indexed, grayscale or truecolor
    // headers and keep the same decode bounds as the other image formats.
    if reader.format().is_none()&&b.len()>=18&&b[1]<=1&&matches!(b[2],1|2|3|9|10|11)
        &&matches!(b[16],8|15|16|24|32)&&b[12..14]!=[0;2]&&b[14..16]!=[0;2]{
        reader.set_format(image::ImageFormat::Tga);
    }
    let mut limits=image::Limits::default();limits.max_image_width=Some(16384);limits.max_image_height=Some(16384);limits.max_alloc=Some(1024*1024*1024);reader.limits(limits);
    Ok(reader.decode()?.into_rgba8())
}
fn jpg(data:&[u8],n:u32,quality:u8)->Result<Vec<u8>>{
    let mut out=vec![];
    JpegEncoder::new_with_quality(&mut out,quality).encode(data,n,n,image::ExtendedColorType::Rgb8)?;Ok(out)
}
/// JPEG quality of a relief tile's height. Height steers parallax, not
/// shading, which reads the normal map.
const RELIEF_QUALITY:u8=90;
fn grey(data:&[u8],n:u32,quality:u8)->Result<Vec<u8>>{
    let mut out=vec![];
    JpegEncoder::new_with_quality(&mut out,quality).encode(data,n,n,image::ExtendedColorType::L8)?;Ok(out)
}
pub fn encode(edge:u32,slot:u32,flags:u32,rgb:&[u8],response:&[u8],extra:&[u8])->Result<Vec<u8>>{
    let mut out=b"MAT1".to_vec();
    let deflate=||miniz_oxide::deflate::compress_to_vec(extra,5);
    let (base,material,alpha)=if edge<1024{(jpg(rgb,edge,89)?,jpg(response,edge,88)?,deflate())}else{
        std::thread::scope(|s|{
            let base=s.spawn(||jpg(rgb,edge,89));let material=s.spawn(||jpg(response,edge,88));let alpha=deflate();
            Ok::<_,anyhow::Error>((joined(base)?,joined(material)?,alpha))
        })?
    };
    for n in [slot,edge,flags,base.len()as u32,material.len()as u32,alpha.len()as u32]{out.extend_from_slice(&n.to_le_bytes())}
    out.extend(base);out.extend(material);out.extend(alpha);Ok(out)
}
fn joined<T>(thread:std::thread::ScopedJoinHandle<T>)->T{thread.join().unwrap_or_else(|e|std::panic::resume_unwind(e))}
#[derive(Default,PartialEq)]
pub struct Maps{
    pub color:Option<RgbaImage>,pub normal:Option<RgbaImage>,pub orm:Option<RgbaImage>,
    pub roughness:Option<RgbaImage>,pub metallic:Option<RgbaImage>,pub ao:Option<RgbaImage>,pub alpha:Option<RgbaImage>,
}
pub fn texture_edge(settings:&Value)->Result<u32>{
    let edge=settings.int("textureEdge",512)?;
    ensure!(matches!(edge,512|1024|2048|4096|8192),"textureEdge must be 512, 1024, 2048, 4096 or 8192");
    Ok(edge)
}
/// A virtual source is cut into tiles that stream by camera demand. 4096 and
/// 8192 always stream this way, `virtual:true` also takes 1024 and 2048.
/// Alpha-blended surfaces stream through the same tile cache (driven by CPU
/// screen-coverage demand) so 4K/8K translucent materials add zero new bindings.
pub fn virtual_edge(settings:&Value,cap:u32,limit:u32,_flags:u32)->Option<u32>{
    if !(cap>=4096||settings.flag("virtual")){return None}
    material::tiled::VIRTUAL_EDGES.into_iter().rev().find(|edge|*edge<=limit.min(cap))
}
impl Maps{
    pub fn encode(&self,slot:u32,flags:u32,settings:&Value)->Result<Vec<u8>>{
        self.encode_with(slot,flags,settings,self)
    }
    /// Additional packets are independent of the conventional tiers. Model
    /// import supplies its legacy 512 source for byte-identical fallback.
    pub fn encode_with(&self,slot:u32,flags:u32,settings:&Value,base:&Maps)->Result<Vec<u8>>{
        let cap=texture_edge(settings)?;
        let mut out=base.encode_levels(slot,flags,settings,&material::EDGES)?;
        if cap>512{
            let limit=[&self.color,&self.normal,&self.orm,&self.roughness,&self.metallic,&self.ao,&self.alpha]
                .into_iter().filter_map(Option::as_ref).map(|im|im.width().max(im.height()))
                .max().unwrap_or_default().min(cap);
            if let Some(edge)=virtual_edge(settings,cap,limit,flags){
                out.extend(self.encode_virtual(flags,settings,edge)?);
            }else if let Some(edge)=material::detail::DETAIL_EDGES.into_iter().rev().find(|edge|*edge<=limit.min(2048)){
                out.extend(self.encode_levels(slot,flags,settings,&[edge])?);
            }
        }
        Ok(out)
    }
    fn encode_levels(&self,slot:u32,flags:u32,settings:&Value,edges:&[u32])->Result<Vec<u8>>{
        ensure!((slot as usize)<material::MAX_LAYERS,"material slots are 0..{}",material::MAX_LAYERS-1);
        ensure!(material::valid_flags(flags),"invalid material flags");
        let mut out=vec![];
        for &n in edges{
            if flags&material::ALPHA!=0 && n<edges[edges.len()-1] {continue}
            let (mut rgb,mut response,mut extra)=self.planes(n,settings)?;
            if flags&material::ALPHA!=0 {
                // Build every staged tile from a common source. Independent
                // resizes of the opacity map would change silhouette on load.
                let mut color4=Vec::with_capacity(n as usize*n as usize*4);
                let mut params=Vec::with_capacity(color4.capacity());
                for ((color,param),a) in rgb.chunks_exact(3).zip(response.chunks_exact(3)).zip(extra.chunks_exact(2)) {
                    color4.extend([color[0],color[1],color[2],a[0]]);
                    params.extend([param[0],param[1],param[2],a[1]]);
                }
                material::filter::pad(&mut color4,&mut params,n as usize);
                let tile=material::Tile{slot,edge:n,flags,color:color4,response:params};
                let mut levels=Vec::new();
                tile.levels(|edge,color,params|{
                    if !edges.contains(&edge){return}
                    rgb.clear();response.clear();extra.clear();
                    for (a,b) in color.chunks_exact(4).zip(params.chunks_exact(4)){
                        rgb.extend_from_slice(&a[..3]);response.extend_from_slice(&b[..3]);
                        extra.extend([a[3],b[3]]);
                    }
                    levels.push(encode(edge,slot,flags,&rgb,&response,&extra));
                });
                for result in levels.into_iter().rev(){out.extend(result?)}
            } else {
                out.extend(encode(n,slot,flags,&rgb,&response,&extra)?);
            }
        }
        Ok(out)
    }
}
impl Maps{
    /// Colour, normal XY with roughness, and alpha with metal at `n` square.
    fn planes(&self,n:u32,settings:&Value)->Result<(Vec<u8>,Vec<u8>,Vec<u8>)>{
        let flip=settings.flag("flipGreen");
        let mul=settings["gain"].as_f64().unwrap_or(1.0).clamp(0.05,4.0)as f32;
        let factor=settings["roughness"].as_f64().unwrap_or(0.74).clamp(0.,1.)as f32;
        let default_m=settings["metallic"].as_f64().unwrap_or(0.).clamp(0.,1.)as f32;
        let resize=|img:&Option<RgbaImage>|img.as_ref().map(|img|image::imageops::resize(img,n,n,FilterType::Triangle));
        let sources=[&self.color,&self.normal,&self.orm,&self.ao,&self.roughness,&self.metallic,&self.alpha];
        let [base,norm,orm,ao,rough,metal,alpha]=if n<1024{sources.map(resize)}else{
            std::thread::scope(|s|sources.map(|image|image.is_some().then(||s.spawn(||resize(image)))).map(|t|t.and_then(joined)))
        };
        let base=base.context("missing albedo image")?;
        let mut rgb=vec![];let mut response=vec![];let mut extra=vec![];
        for (x,y,b)in base.enumerate_pixels(){
            let pixel=|m:&Option<RgbaImage>,d:[u8;4]|m.as_ref().map_or(d,|img|img.get_pixel(x,y).0);
            let [mut occ,mut r,mut m,_]=pixel(&orm,[255,(factor*255.)as u8,(default_m*255.)as u8,255]);
            occ=pixel(&ao,[occ;4])[0];r=pixel(&rough,[r;4])[0];m=pixel(&metal,[m;4])[0];
            let [nx,ny,_,_]=pixel(&norm,[128,128,255,255]);
            let shade=(0.37+0.63*occ as f32/255.).sqrt()*mul;
            for c in &b.0[..3]{rgb.push((*c as f32*shade).round().clamp(0.,255.)as u8)}
            response.extend([nx,if flip{255-ny}else{ny},r]);
            extra.extend([pixel(&alpha,[b[3];4])[0],m]);
        }
        Ok((rgb,response,extra))
    }
    /// Every level above the 512 array as bordered tiles in pages. Each
    /// level is resampled from the source as the 512 and 256 packets are, so
    /// tiles and array agree where the trilinear blend crosses between them.
    /// A cutout's levels come from its finest one as its mips do, so each
    /// keeps the covered area at the material's cutoff.
    pub fn encode_virtual(&self,flags:u32,settings:&Value,edge:u32)->Result<Vec<u8>>{
        if flags&material::ALPHA==0{return tile_pages(edge,flags,false,|n|self.planes(n,settings))}
        material::tiled::check_edge(edge).map_err(anyhow::Error::msg)?;
        let (rgb,response,extra)=self.planes(edge,settings)?;
        let (mut color,mut params)=rgba_pair(&rgb,&response,&extra);
        drop((rgb,response,extra));
        material::filter::pad(&mut color,&mut params,edge as usize);
        let mut out=vec![];
        let mut failed=None;
        material::Tile{slot:0,edge,flags,color,response:params}.levels(|n,color,params|{
            if n<=material::tiled::BASE||failed.is_some(){return}
            match cut_level(edge,(edge/n).ilog2(),flags,false,color,params){
                Ok(pages)=>out.extend(pages),
                Err(e)=>failed=Some(e),
            }
        });
        failed.map_or(Ok(out),Err)
    }
}
/// Colour with alpha and response with metal, RGBA each, from the three
/// planes `encode` takes.
fn rgba_pair(rgb:&[u8],response:&[u8],extra:&[u8])->(Vec<u8>,Vec<u8>){
    let mut color=Vec::with_capacity(rgb.len()/3*4);let mut params=Vec::with_capacity(color.capacity());
    for ((c,r),e) in rgb.chunks_exact(3).zip(response.chunks_exact(3)).zip(extra.chunks_exact(2)){
        color.extend([c[0],c[1],c[2],e[0]]);
        params.extend([r[0],r[1],r[2],e[1]]);
    }
    (color,params)
}
/// Cut the levels of a virtual source into pages. `planes` gives colour,
/// response and extra bytes of one level at `n` square, as `encode` takes.
/// A relief map's height, the first extra byte, moves to a greyscale JPEG
/// plane of its own. See art::material::tiled::RELIEF_PLANES.
pub fn tile_pages(edge:u32,flags:u32,relief:bool,mut planes:impl FnMut(u32)->Result<(Vec<u8>,Vec<u8>,Vec<u8>)>)->Result<Vec<u8>>{
    use material::tiled;
    tiled::check_edge(edge).map_err(anyhow::Error::msg)?;
    let mut out=vec![];
    for level in 0..tiled::levels(edge){
        let (rgb,response,extra)=planes(edge>>level)?;
        let (color,params)=rgba_pair(&rgb,&response,&extra);
        drop((rgb,response,extra));
        out.extend(cut_level(edge,level,flags,relief,&color,&params)?);
    }
    Ok(out)
}
/// The pages of one level, given as RGBA colour and response.
fn cut_level(edge:u32,level:u32,flags:u32,relief:bool,color:&[u8],params:&[u8])->Result<Vec<u8>>{
    use material::tiled::{self,SLOT};
    let n=edge>>level;
    let side=tiled::side(edge,level);
    let span=tiled::tiles(edge,level)/side;
    let cut=|at:&u32|{
        let (gx,gy)=(at%span,at/span);
        let mut tiles=Vec::with_capacity((side*side)as usize);
        for ty in gy*side..(gy+1)*side{for tx in gx*side..(gx+1)*side{
            let a=tiled::window(&color,n,tx,ty);let b=tiled::window(&params,n,tx,ty);
            let mut c3=Vec::with_capacity((SLOT*SLOT*3)as usize);let mut r3=Vec::with_capacity(c3.capacity());
            let mut e2=Vec::with_capacity((SLOT*SLOT*2)as usize);
            let mut height=Vec::with_capacity(if relief{(SLOT*SLOT)as usize}else{0});
            for (p,q) in a.chunks_exact(4).zip(b.chunks_exact(4)){
                c3.extend_from_slice(&p[..3]);r3.extend_from_slice(&q[..3]);
                if relief{height.push(p[3]);e2.extend([255,q[3]])}else{e2.extend([p[3],q[3]])}
            }
            let mut tile=vec![jpg(&c3,SLOT,89)?,jpg(&r3,SLOT,88)?,miniz_oxide::deflate::compress_to_vec(&e2,5)];
            if relief{tile.push(grey(&height,SLOT,RELIEF_QUALITY)?)}
            tiles.push(tile);
        }}
        Ok(tiled::write_page(edge,level,gx,gy,flags,&tiles))
    };
    // Every page is a picture by itself, so they are made side by side and
    // written in order.
    let pages:Vec<u32>=(0..span*span).collect();
    let threads=std::thread::available_parallelism().map_or(1,|n|n.get()).min(8);
    let made=std::thread::scope(|s|{
        let parts:Vec<_>=pages.chunks(pages.len().div_ceil(threads).max(1)).map(|part|s.spawn(||part.iter().map(cut).collect::<Result<Vec<_>>>())).collect();
        parts.into_iter().map(joined).collect::<Result<Vec<_>>>()
    })?;
    Ok(made.concat().concat())
}
fn find(files:&BTreeMap<String,Vec<u8>>,key:&str,choices:&[&str],a:&Value)->Result<Option<RgbaImage>>{
    if let Some(value)=a["maps"].get(key){
        if value.is_null(){return Ok(None)}
        let name=value.as_str().context("map needs a filename")?;
        return Ok(Some(rgba(files.get(name).with_context(||format!("missing {name}"))?)?))
    }
    for suffix in choices{
        for(name,b)in files{
            let stem=Path::new(name).file_stem().and_then(|s|s.to_str()).unwrap_or("").to_lowercase();
            if stem.ends_with(suffix)&&!stem.contains("billboard"){return Ok(Some(rgba(b)?))}
        }
    }
    Ok(None)
}
pub fn maps(files:&BTreeMap<String,Vec<u8>>,a:&Value)->Result<Maps>{
    Ok(Maps{
        color:find(files,"color",&["_b-o","_b","_basecolor","_base_color","basiccolor","_albedo","_diffuse"],a)?,
        normal:find(files,"normal",&["_n","_normal","normal"],a)?,
        orm:find(files,"orm",&["_orm"],a)?,
        roughness:find(files,"roughness",&["_roughness"],a)?,
        metallic:find(files,"metallic",&["_metallic","_metalness"],a)?,
        ao:find(files,"occlusion",&["_ao"],a)?,
        alpha:find(files,"alpha",&["_opacity","_alpha"],a)?,
    })
}
/// A surface name owns its slot until explicitly moved. New automatic
/// bindings are visual-only, even when the first free slot is a terrain role.
pub fn binding(p:&Project,key:&str,request:&Value,settings:&Value,default_flags:u32)->Result<(u32,u32)>{
    let invalid_slot=material::MAX_LAYERS as u32;
    let used=p.assets.iter().filter(|(id,a)|a.format=="surface"&&*id!=key)
        .map(|(_,a)|a.settings.int("slot",invalid_slot)).collect::<Result<BTreeSet<_>>>()?;
    let old=p.assets.get(key).filter(|a|a.format=="surface");
    if let (Some(a),Some(b))=(request.get("slot"),settings.get("slot")){
        ensure!(a==b,"conflicting slot and settings.slot");
    }
    let auto=request.get("slot").is_none()&&settings.get("slot").is_none();
    let slot=if !auto{
        request.int("slot",settings.int("slot",invalid_slot)?)?
    }else if let Some(prev)=old{prev.settings.int("slot",invalid_slot)?}else{
        (0..material::MAX_LAYERS as u32).find(|i|!used.contains(i)).context("all named surface slots are occupied")?
    };
    ensure!(slot<material::MAX_LAYERS as u32&&!used.contains(&slot),"missing, invalid or duplicate material slot {slot}");
    let prior=if let Some(prev)=old.filter(|_|auto){prev.settings.int("flags",0)?}else{default_flags};
    let mut flags=settings.int("flags",prior)?;
    if settings.flag("visual")||auto&&(old.is_none()||prior&material::MODEL!=0){flags|=material::MODEL}
    Ok((slot,flags))
}
/// Local images and map archives share the Fab cooker. An automatic slot
/// belongs to the named Visual only and never changes a global terrain role.
pub fn import_local(p:&Project,key:&str,format:&str,raw:&[u8],settings:&Value)->Result<(Vec<u8>,Value)>{
    let fields=settings.get("maps");
    if let Some(names)=fields{
        ensure!(format=="zip"&&names.is_object(),"supply a ZIP to select map filenames");
    }
    let selection=if format=="glb"||settings.get("material").is_some(){
        ensure!(matches!(format,"zip"|"glb"),"settings.material requires a GLB or ZIP");
        Some(crate::importers::select_embedded_surface(raw,settings)?)
    }else{None};
    let ordinary;
    let set=if let Some(source)=&selection{&source.maps}else{
        ordinary=if format=="zip"{
            maps(&archive(raw)?,settings)?
        }else{
            Maps{color:Some(rgba(raw)?),..Default::default()}
        };
        &ordinary
    };
    let base=set.color.as_ref().context("missing albedo image. Set settings.maps.color to the archive member name")?;
    let alpha=set.alpha.is_some()||base.pixels().any(|p|p[3]<255);
    ensure!(settings.int("flags",0)?<material::MODEL,"surface flags use the five low bits");
    let (slot,flags)=binding(p,key,settings,settings,if alpha{material::ALPHA}else{0})?;
    let content=set.encode(slot,flags,settings)?;
    let mut report=json!({"kind":"surface","slot":slot,"flags":flags,"visualOnly":flags&material::MODEL!=0,
        "levels":material::parse(&content).map_err(anyhow::Error::msg)?.iter().map(|t|t.edge).collect::<Vec<_>>(),"sourceSize":[base.width(),base.height()],
        "channels":{"color":true,"normal":set.normal.is_some(),"orm":set.orm.is_some(),
            "occlusion":set.ao.is_some(),"metallic":set.metallic.is_some(),"roughness":set.roughness.is_some(),"alpha":alpha}});
    if let Some(source)=selection{source.report(&mut report)}
    Ok((content,report))
}
pub fn local_source(root:&Path,hash:&str)->Result<(Value,Vec<u8>)>{
    let meta=fab::metadata(root,hash)?;
    let data=fs::read(fab::source(root,hash)?)?;
    ensure!(world::digest(&data)==hash&&meta["bytes"]==data.len()as u64,"source integrity failure");Ok((meta,data))
}
pub fn stage(root:&Path,p:&mut Project,key:&str,source:&Value,format:&str,content:&[u8],settings:&Value,a:&Value)->Result<Value>{
    let license=match source.opt("license"){
        Some("CC-BY")=>"CC BY 4.0",Some("CC0"|"CC-0")=>"CC0 1.0",Some("MIT")=>"MIT",_=>"Fab Standard"
    };
    stage_record(root,p,key,source,format,content,settings,a,license)
}
/// Generated project assets carry the author's own terms, independent of the
/// marketplace license identifiers normalized by stage().
pub fn stage_authored(root:&Path,p:&mut Project,key:&str,source:&Value,format:&str,content:&[u8],settings:&Value,a:&Value)->Result<Value>{
    stage_record(root,p,key,source,format,content,settings,a,source.text("license")?)
}
fn stage_record(root:&Path,p:&mut Project,key:&str,source:&Value,format:&str,content:&[u8],settings:&Value,a:&Value,license:&str)->Result<Value>{
    let key=id(key)?;
    let hash=world::digest(content);let mut settings=settings.clone();
    settings["provenance"]=source.clone();
    let record=Asset{digest:hash.clone(),format:format.into(),source:assets::source_name(&hash,format),license:license.into(),
        author:source.text("seller")?.into(),distribute:true,bytes:content.len(),settings};
    let old=p.assets.insert(key.to_string(),record.clone());
    // The pin stays out of the reply: it carries the whole rig and its keys.
    let pin=crate::pose_binding::replaced(p,key,old.as_ref(),content,a.flag("rebind"))?;
    assets::validate(p)?;
    if !a.flag("dryRun"){assets::persist(root,&hash,content)?;}
    let mut out=json!({"id":key,"asset":record,"source":source["uid"],"modifications":"Resampled, packed and optimized for real-time rendering"});
    if let Some(pin)=pin{out["binding"]=pin}
    Ok(out)
}
pub fn import(root:&Path,p:&mut Project,a:&Value)->Result<Value>{
    if a.opt("kind")==Some("model"){return crate::importers::from_fab(root,p,a)}
    if a.opt("kind")==Some("prototype"){return crate::importers::import_prototype(root,p,a)}
    let hash=a.text("digest")?;let key=id(a.text("id")?)?;
    let (meta,raw)=local_source(root,hash)?;
    let settings=a.get("settings").cloned().unwrap_or_else(||json!({}));
    match a.opt("kind").unwrap_or("surface"){
        "surface"=>{
            let (slot,flags)=binding(p,key,a,&settings,0)?;
            let mut report=json!({"slot":slot,"flags":flags,"importer":1,"settings":settings});
            if flags&material::MODEL!=0{report["visualOnly"]=json!(true)}
            let embedded=raw.starts_with(b"glTF")||settings.get("material").is_some();
            let set=if embedded{
                let source=crate::importers::select_embedded_surface(&raw,&settings)?;
                source.report(&mut report);
                source.maps
            }else{maps(&archive(&raw)?,&settings)?};
            let content=set.encode(slot,flags,&settings)?;
            if embedded||settings.get("textureEdge").is_some(){
                report["levels"]=json!(material::parse(&content).map_err(anyhow::Error::msg)?.iter().map(|t|t.edge).collect::<Vec<_>>());
                let pages=material::tiled::stream_pages(&content).map_err(anyhow::Error::msg)?;
                if let Some(edge)=material::tiled::check_pages(&pages,flags).map_err(anyhow::Error::msg)?{
                    report["virtualTexture"]=json!({"edge":edge,"pages":pages.len(),"tiles":material::tiled::total_tiles(edge),
                        "bytes":pages.iter().map(|p|p.bytes.len()).sum::<usize>(),"tile":material::tiled::TILE,"border":material::tiled::BORDER});
                }
            }
            stage(root,p,key,&meta,"surface",&content,&report,a)
        }
        "mesh"=>{
            let bytes=if raw.starts_with(b"PK"){
                let files=archive(&raw)?;
                files.into_iter().find(|(path,_)|path.to_lowercase().ends_with(".glb")).context("a static embedded GLB file is required")?.1
            }else{raw};
            crate::importers::parse_static_gltf(&bytes,&settings)?;
            stage(root,p,key,&meta,"glb",&bytes,&settings,a)
        }
        _=>bail!("expected model, surface, prototype or mesh")
    }
}
/// Write each virtual page of a material stream to its own file.
fn write_pages(dir:&Path,slot:u32,flags:u32,stream:&[u8])->Result<Option<u32>>{
    let pages=material::tiled::stream_pages(stream).map_err(anyhow::Error::msg)?;
    let edge=material::tiled::check_pages(&pages,flags).map_err(anyhow::Error::msg)?;
    let files=pages.iter().map(|page|(dir.join(material::tiled::page_file(slot,page.level,page.x,page.y)),page.bytes)).collect::<Vec<_>>();
    project::fresh(&files)?;
    Ok(edge)
}
pub fn bake(root:&Path,p:&Project,index:&mut art::scene::Manifest,dir:&Path)->Result<()>{
    bake_with_models(root,p,index,dir,vec![])
}
pub fn bake_with_models(root:&Path,p:&Project,index:&mut art::scene::Manifest,dir:&Path,layers:Vec<(Layer,Vec<u8>)>)->Result<()>{
    let mut occupied=BTreeSet::new();let mut small=vec![];
    for (k,a)in &p.assets{
        if a.format!="surface"{continue}
        let data=assets::bytes(root,a)?;
        let slot=a.settings.int("slot",material::MAX_LAYERS as u32)?;let flags=a.settings.int("flags",0)?;
        ensure!(occupied.insert(slot),"duplicate texture slot {slot}");
        let stream=material::parse(&data).map_err(anyhow::Error::msg)?;
        let detail_edge=material::detail::stack(&stream).map_err(anyhow::Error::msg)?;
        let base=stream[0].decode().map_err(anyhow::Error::msg)?;
        let average=Some(average(&base.color,true));
        let coverage=(flags&material::ALPHA!=0).then(||material::mean_coverage(&base.color));
        for tile in stream{
            let edge=tile.edge;
            ensure!(tile.slot==slot&&tile.flags==flags,"material metadata mismatch");
            if edge==material::initial_edge(slot,flags){small.extend_from_slice(tile.bytes)}
            if edge!=64{project::atomic(dir.join(format!("materials/{slot}-{edge}.mat")),tile.bytes)?}
        }
        let virtual_edge=write_pages(dir,slot,flags,&data)?;
        index.materials.push(Layer{slot,flags,id:k.clone(),average,coverage,detail_edge,virtual_edge,digest:Some(a.digest.clone()),..Default::default()});
    }
    for(layer,bytes)in layers{
        let slot=layer.slot;
        ensure!(occupied.insert(slot),"duplicate model texture layer {slot}");
        let tiles=material::parse(&bytes).map_err(anyhow::Error::msg)?;
        for tile in tiles{
            let edge=tile.edge;
            if edge==64{small.extend_from_slice(tile.bytes)}
            else{project::atomic(dir.join(format!("materials/{slot}-{edge}.mat")),tile.bytes)?}
        }
        ensure!(write_pages(dir,slot,layer.flags,&bytes)?==layer.virtual_edge,"virtual material pages do not match layer {slot}");
        index.materials.push(layer);
    }
    if !small.is_empty(){project::atomic(dir.join("materials/coarse.mat"),small)?}
    index.materials.sort_by_key(|m|m.slot);
    material::detail::Layout::new(&index.materials).map_err(anyhow::Error::msg)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_edge_and_alpha_blended_virtual_routing_support_4k_and_8k() {
        for edge in [512u32, 1024, 2048, 4096, 8192] {
            assert_eq!(texture_edge(&json!({"textureEdge": edge})).unwrap(), edge);
        }
        assert!(texture_edge(&json!({"textureEdge": 16384})).is_err());

        // Alpha-blended (ALPHA without CUTOUT) routes through virtual tiles at 4096 and 8192.
        let blended = material::ALPHA | material::MODEL;
        assert_eq!(virtual_edge(&json!({}), 4096, 4096, blended), Some(4096));
        assert_eq!(virtual_edge(&json!({}), 8192, 8192, blended), Some(8192));
        assert_eq!(virtual_edge(&json!({}), 8192, 4096, blended), Some(4096));
        assert_eq!(virtual_edge(&json!({"virtual": true}), 2048, 2048, blended), Some(2048));
        // Without virtual:true, 1024/2048 stay on the whole-pyramid detail arrays.
        assert_eq!(virtual_edge(&json!({}), 2048, 4096, blended), None);

        // Encoding an alpha-blended virtual surface emits valid MVP1 pages alongside MAT1 fallback.
        let img = RgbaImage::from_fn(1024, 1024, |x, y| {
            image::Rgba([(x & 255) as u8, (y & 255) as u8, 128, ((x + y) & 255) as u8])
        });
        let maps = Maps { color: Some(img), ..Default::default() };
        let encoded = maps.encode(500, blended, &json!({"textureEdge": 4096})).unwrap();
        let tiles = material::parse(&encoded).unwrap();
        assert_eq!(tiles.len(), 3);
        assert_eq!(tiles[0].slot, 500);
        let pages = material::tiled::stream_pages(&encoded).unwrap();
        assert_eq!(material::tiled::check_pages(&pages, blended).unwrap(), Some(1024));
    }
}
