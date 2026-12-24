//! A mesh and a flipbook of the project as the bytes that the shaders read.
//! The effect carries both itself: triangles as numbers and the pictures of
//! the sheet as `pixels`, which the authoring commands make from the PNG file.
//! So every player draws them without opening a file.
use super::*;
use base64::{Engine as _,engine::general_purpose::STANDARD};
use miniz_oxide::inflate::decompress_to_vec_zlib_with_limit as inflate;

/// What the renderer uploads. Empty without a mesh or a sheet.
#[derive(Clone,Default)]
pub struct Bank{pub forms:std::sync::Arc<Vec<u8>>,pub atlas:std::sync::Arc<Vec<u8>>}

fn sha(bytes:&[u8])->String{crate::sha256::hex(bytes)}
fn block(dst:&mut Vec<u8>,value:Vec4){
    for x in value{dst.extend(x.to_le_bytes())}
}
fn stream(d:&Value,field:&str)->Check<Vec<Vec3>>{
    let rows=arr(d,field,3,196_608)?;
    if rows.len()%3!=0{return Err(format!("{field} needs whole triangles"))}
    let mut out=Vec::new();
    for (i,v) in rows.iter().enumerate(){
        out.push(vector(v,&format!("{field}[{i}]"))?)
    }
    Ok(out)
}
fn geometry(d:&Value)->Check<(Value,Vec<u8>)>{
    fields(d,"fine coarse material provenance file sha256")?;
    let material=match d.get("material"){
        Some(v)=>color(v)?,
        None=>[1.,1.,1.,0.28],
    };
    if material.iter().any(|n|*n>16.){return Err("expected RGB in 0..16 and roughness in 0..1".into())}
    if let Some(r)=d.get("provenance"){
        fields(r,"asset revision digest meshId pin piece")?;
        name(string(r,"asset")?)?;
        for label in ["revision","digest","meshId","pin"]{string(r,label)?;}
        uint(r,"piece",0,0,65535)?;
    }else if d.get("sha256").is_some()||d.get("file").is_some(){
        return Err("external meshes require models.mesh provenance".into())
    }
    let fine=stream(d,"fine")?;
    let coarse=if d.get("coarse").is_some(){stream(d,"coarse")?}else{fine.clone()};
    let mut lo=[f32::MAX;3];
    let mut hi=[f32::MIN;3];
    for p in fine.iter().chain(&coarse){
        for i in 0..3{lo[i]=lo[i].min(p[i]);hi[i]=hi[i].max(p[i]);}
    }
    let center:Vec3=std::array::from_fn(|i|0.5*(lo[i]+hi[i]));
    let radius=fine.iter().chain(&coarse).map(|p|{
        (0..3).map(|i|(p[i]-center[i]).powi(2)).sum::<f32>()
    }).fold(0.,f32::max).sqrt();
    let diameter=2.*radius;
    if diameter<1e-7{return Err("degenerate mesh".into())}
    let count=fine.len().max(coarse.len());
    let mut raw=Vec::new();
    block(&mut raw,material);
    block(&mut raw,[fine.len() as f32,coarse.len() as f32,count as f32,0.]);
    for stream in [&fine,&coarse]{
        for p in stream{
            block(&mut raw,std::array::from_fn(|i|if i<3{(p[i]-center[i])/diameter}else{1.}))
        }
        raw.resize(raw.len()+16*(count-stream.len()),0)
    }
    Ok((json!({"fine":fine.len(),"coarse":coarse.len(),"vertices":count,"material":material,
        "center":center,"diameter":diameter,"model":d["provenance"]}),raw))
}
#[cfg(feature="author")]
fn checked_file<'a>(d:&Value,files:&'a Files)->Check<&'a [u8]>{
    let label=name(string(d,"file")?)?;
    let bytes=files.get(label).map(Vec::as_slice).ok_or_else(||format!("missing input {label}"))?;
    let hash=sha(bytes);
    if string(d,"sha256")?!=hash{return Err(format!("input {label} has sha256 {hash}"))}
    Ok(bytes)
}
/// Tile width and height, then the size of the whole picture.
fn extent(d:&Value)->Check<[u32;4]>{
    let w=uint(d,"tileWidth",0,1,8192)?;
    let h=uint(d,"tileHeight",0,1,8192)?;
    let cols=uint(d,"columns",1,1,256)?;
    let rows=uint(d,"rows",1,1,256)?;
    let width=w.checked_mul(cols).ok_or("sheet width overflow")?;
    let height=h.checked_mul(rows).ok_or("sheet height overflow")?;
    if width>8192||height>8192||u64::from(width)*u64::from(height)>8192*8192{
        return Err("expected at most 67108864 pixels (8192x8192) and axes <=8192".into())
    }
    Ok([w,h,width,height])
}
fn sheet(d:&Value)->Check<(Value,Vec<u8>)>{
    fields(d,"file sha256 columns rows frames tileWidth tileHeight padding fps colorSpace loop interpolate mask pixels")?;
    let [w,h,width,height]=extent(d)?;
    let (columns,rows)=(width/w,height/h);
    let frames=uint(d,"frames",columns*rows,1,columns*rows)?;
    let pad=uint(d,"padding",0,0,(w.min(h)-1)/2)?;
    let fps=num(d,"fps",0.,0.,480.)?;
    let space=selector(d,"colorSpace","linear srgb","srgb")?;
    let flags=space|((flag(d,"loop")? as u32)<<1)|((flag(d,"interpolate")? as u32)<<2);
    let Some(packed)=d.get("pixels") else{
        return Err("the pictures are missing. Pass the PNG in files to vfx.create and use the effect that it returns".into())
    };
    let size=(width as usize)*(height as usize)*4;
    let rgba=packed.as_str().and_then(|s|STANDARD.decode(s).ok()).and_then(|b|inflate(&b,size).ok())
        .filter(|b|b.len()==size).ok_or_else(||format!("pixels do not hold {width}x{height} pixels. Pass the PNG in files again"))?;
    let mut raw=Vec::new();
    for n in [w,h,columns,rows,frames,pad,fps.to_bits(),flags]{raw.extend(n.to_le_bytes())}
    raw.extend(rgba);
    Ok((json!({"asset":d["file"],"source":d["sha256"],"mask":d["mask"],"frames":frames,"columns":columns,"rows":rows,
        "width":width,"height":height,"fps":fps,"loop":flags&2!=0,"interpolate":flags&4!=0,"padding":pad,
        "colorSpace":if space==0{"linear"}else{"srgb"}}),raw))
}
#[cfg(feature="author")]
fn pixels(d:&Value,files:&Files)->Check<Value>{
    let [_,_,width,height]=extent(d)?;
    let data=checked_file(d,files)?;
    let mut rgba=bake::decode_png(data,width,height,false)?;
    // A separately licensed coverage image may hide the baked background.
    // Preserve the original alpha, unassociated RGB and each file's digest.
    if let Some(matte)=d.get("mask"){
        fields(matte,"file sha256 channel invert")?;
        let channel=selector(matte,"channel","red green blue alpha","alpha")? as usize;
        let reverse=flag(matte,"invert")?;
        let raw=checked_file(matte,files)?;
        let bytes=bake::decode_png(raw,width,height,false)?;
        for (out,pixel) in rgba.chunks_exact_mut(4).zip(bytes.chunks_exact(4)){
            let value=if reverse{255-pixel[channel]}else{pixel[channel]};
            out[3]=((out[3] as u32*value as u32+127)/255) as u8;
        }
    }
    Ok(json!(STANDARD.encode(miniz_oxide::deflate::compress_to_vec_zlib(&rgba,8))))
}
/// Check the files that a mesh and a sheet name, and put the pictures of the sheet into the effect.
/// An effect that already has them needs no file.
#[cfg(feature="author")]
pub fn include(doc:&mut Value,files:&Files)->Check<()>{
    if let Some(items)=doc.get_mut("members").and_then(Value::as_array_mut){
        for m in items{if let Some(src)=m.get_mut("source"){include(src,files)?}}
    }
    if let Some(d)=doc.pointer("/graphics/geometry").filter(|d|d.get("provenance").is_some()){
        checked_file(d,files).map_err(|e|format!("graphics.geometry.{e}"))?;
    }
    if let Some(d)=doc.pointer_mut("/graphics/sheet"){
        let given=d["file"].as_str().is_some_and(|f|files.contains_key(f));
        if given||d.get("pixels").is_none(){
            let packed=pixels(d,files).map_err(|e|format!("graphics.sheet.{e}"))?;
            d["pixels"]=packed;
        }
    }
    Ok(())
}
pub fn compile(doc:&Value,report:&mut Value)->Check<Bank>{
    let mut bank=Bank::default();
    let mut items=BTreeMap::new();
    let mut merged=Object::new();
    for src in std::iter::once(doc).chain(doc["members"].as_array().into_iter().flatten().map(|item|&item["source"])){
        let Some(row)=src.get("graphics") else {continue};
        fields(row,"geometry sheet")?;
        for (k,recipe) in obj(row,"graphics")?{
            if merged.get(k).is_some_and(|prev|prev!=recipe){
                return Err(format!("graphics.{k}: linked assets require the same bank or an explicit shared recipe"))
            }
            merged.insert(k.clone(),recipe.clone());
        }
    }
    for (name,d) in merged{
        let target=if name=="geometry"{"forms"}else{"atlas"};
        let (mut info,bytes)=if name=="geometry"{geometry(&d)}else{sheet(&d)}
            .map_err(|e|format!("graphics.{name}.{e}"))?;
        info["sha256"]=json!(sha(&bytes));
        info["bytes"]=json!(bytes.len());
        *(if name=="geometry"{&mut bank.forms}else{&mut bank.atlas})=bytes.into();
        items.insert(target,info);
    }
    report["graphics"]=json!(items);
    Ok(bank)
}
