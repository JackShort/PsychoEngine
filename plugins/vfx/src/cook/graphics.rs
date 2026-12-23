//! Project art becomes immutable product buffers for this invocation.
//! Runtime WebGPU never opens a file or invokes the cooker.
use super::*;

fn sha(bytes:&[u8])->String{crate::sha256::hex(bytes)}
fn block(dst:&mut Vec<u8>,value:Vec4){
    for x in value{dst.extend(x.to_le_bytes())}
}
fn stream(d:&Value,field:&str)->Check<Vec<Vec3>>{
    let rows=arr(d,field,3,768)?;
    if rows.len()%3!=0{return Err(format!("{field} needs whole triangles"))}
    let mut out=Vec::new();
    for (i,v) in rows.iter().enumerate(){
        out.push(vector(v,&format!("{field}[{i}]"))?)
    }
    Ok(out)
}
fn geometry(d:&Value,files:&Files)->Check<(Value,Vec<u8>)>{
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
        checked_file(d,files)?;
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
fn checked_file<'a>(d:&Value,files:&'a Files)->Check<&'a [u8]>{
    let label=name(string(d,"file")?)?;
    let bytes=files.get(label).map(Vec::as_slice).ok_or_else(||format!("missing input {label}"))?;
    let hash=sha(bytes);
    if string(d,"sha256")?!=hash{return Err(format!("input {label} has sha256 {hash}"))}
    Ok(bytes)
}
fn sheet(d:&Value,files:&Files)->Check<(Value,Vec<u8>)>{
    fields(d,"file sha256 columns rows frames tileWidth tileHeight padding fps colorSpace loop interpolate mask")?;
    let data=checked_file(d,files)?;
    let w=uint(d,"tileWidth",0,1,4096)?;
    let h=uint(d,"tileHeight",0,1,4096)?;
    let columns=uint(d,"columns",1,1,256)?;
    let rows=uint(d,"rows",1,1,256)?;
    let frames=uint(d,"frames",columns*rows,1,columns*rows)?;
    let pad=uint(d,"padding",0,0,(w.min(h)-1)/2)?;
    let fps=num(d,"fps",0.,0.,480.)?;
    let space=selector(d,"colorSpace","linear srgb","srgb")?;
    let flags=space|((flag(d,"loop")? as u32)<<1)|((flag(d,"interpolate")? as u32)<<2);
    let width=columns*w;
    let height=rows*h;
    if width>8192||height>8192||width*height>512*512{
        return Err("expected at most 262144 pixels and axes <=8192".into())
    }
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
    let mut raw=Vec::new();
    for n in [w,h,columns,rows,frames,pad,fps.to_bits(),flags]{raw.extend(n.to_le_bytes())}
    raw.extend(rgba);
    Ok((json!({"asset":d["file"],"source":d["sha256"],"mask":d["mask"],"frames":frames,"columns":columns,"rows":rows,
        "width":width,"height":height,"fps":fps,"loop":flags&2!=0,"interpolate":flags&4!=0,"padding":pad,
        "colorSpace":if space==0{"linear"}else{"srgb"}}),raw))
}
pub fn compile(doc:&Value, files:&Files, report:&mut Value, products:&mut Vec<Product>)->Check<()>{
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
        let (mut info,bytes)=if name=="geometry"{geometry(&d,files)}else{sheet(&d,files)}
            .map_err(|e|format!("graphics.{name}.{e}"))?;
        info["product"]=json!(name);
        info["sha256"]=json!(sha(&bytes));
        info["bytes"]=json!(bytes.len());
        products.push(Product::new(&name,RAW,bytes));
        items.insert(target,info);
    }
    report["graphics"]=json!(items);
    Ok(())
}
