//! Import data-only sky, UI and sound sources with no network access at cook time.
//! Archive members are selected explicitly, read into bounded buffers and never executed.
use anyhow::{Context,Result,ensure};
use crate::{error::{Args,id},surfaces};
use serde_json::{json,Value};
use std::{io::{Cursor,Read},path::Path};
use world::Project;

const SOUND:&[&str]=&["wav","flac","ogg","mp3"];
const FONT:&[&str]=&["ttf","otf"];
const UI_IMAGE:&[&str]=&["svg","png"];
const SKY:&[&str]=&["exr","hdr","jpg","jpeg","png"];
fn ext(s:&str)->String{s.rsplit('.').next().unwrap_or("").to_ascii_lowercase()}
fn safe(name:&str)->bool{
    name.len()<=512&&!name.starts_with('/')&&!name.contains('\\')&&!name.split('/').any(|c|c==".."||c.starts_with("__MACOSX")||c.starts_with("._"))
}
pub fn contents(raw:&[u8])->Result<Vec<Value>>{
    let mut z=zip::ZipArchive::new(Cursor::new(raw))?;
    ensure!(z.len()<=65_536,"archive exceeds file count");
    let mut info=vec![];
    for i in 0..z.len(){
        let f=z.by_index(i)?;
        let name=f.name();let e=ext(name);
        if !f.is_file()||f.is_symlink()||!safe(name)||f.enclosed_name().is_none(){continue}
        let kind=if SOUND.contains(&e.as_str()){"audio"}else if SKY.contains(&e.as_str()){"sky"}else if FONT.contains(&e.as_str()){"font"}else if e=="svg"{"image"}else{continue};
        let mut kinds=vec![kind];
        if e=="png"{kinds.push("image")}
        info.push(json!({"file":name,"bytes":f.size(),"kind":kind,"kinds":kinds}));
    }
    Ok(info)
}
fn extract(raw:Vec<u8>,source:&str,choice:Option<&str>,extensions:&[&str])->Result<(String,Vec<u8>)>{
    if !raw.starts_with(b"PK"){
        ensure!(extensions.contains(&ext(source).as_str())&&choice.is_none_or(|name|name==source),"unsupported media file");
        return Ok((source.to_string(),raw))
    }
    let mut z=zip::ZipArchive::new(Cursor::new(raw))?;
    ensure!(z.len()<=65_536,"too many members");
    let mut selected=None;
    for i in 0..z.len(){
        let f=z.by_index(i)?;
        if !extensions.contains(&ext(f.name()).as_str())||f.is_dir()||!safe(f.name())||!choice.is_none_or(|name|name==f.name()){continue}
        ensure!(selected.is_none(),"multiple compatible files, specify settings.file");
        ensure!(f.enclosed_name().is_some()&&!f.is_symlink()&&f.size()<=4*1024*1024*1024,"invalid or oversized media entry");
        selected=Some(i);
    }
    let i=selected.context("no matching image or audio data in source")?;
    let f=z.by_index(i)?;
    let n=f.size();let name=f.name().to_string();
    let mut bytes=Vec::with_capacity(n as usize);
    f.take(n+1).read_to_end(&mut bytes)?;
    ensure!(bytes.len()as u64==n,"media length mismatch");
    Ok((name,bytes))
}
pub fn import(root:&Path,p:&mut Project,a:&Value)->Result<Value>{
    let key=id(a.text("id")?)?;
    let kind=a.text("kind")?;
    let (meta,raw)=surfaces::local_source(root,a.text("digest")?)?;
    let mut s=a.get("settings").cloned().unwrap_or_else(||json!({}));
    ensure!(s.is_object(),"expected settings object");
    let extensions=match kind{"sky"=>SKY,"font"=>FONT,"image"=>UI_IMAGE,"audio"=>SOUND,_=>anyhow::bail!("unsupported media kind")};
    let (name,bytes)=extract(raw,meta.text("file")?,s.opt("file"),extensions)?;
    s["file"]=json!(&name);
    let (format,content)=if kind=="font"{
        let em=s.int("pixelsPerEm",96)?;
        ensure!((32..=256).contains(&em),"pixelsPerEm must be within 32..256");
        let packed=interface::text::bake(&bytes,em as u16).map_err(anyhow::Error::msg)?;
        s["report"]=crate::ui::describe_asset("glyphs",&packed)?;
        s["report"]["pixelsPerEm"]=json!(em);
        s["report"]["outlines"]=json!(false);
        s["interface"]=json!(true);
        ("glyphs",packed)
    }else if kind=="image"{
        let format=if ext(&name)=="png"{"png"}else{"svg"};
        s["report"]=crate::ui::describe_asset(format,&bytes)?;
        s["interface"]=json!(true);
        (format,bytes)
    }else if kind=="sky"{
        let gain=s.get("exposure").and_then(Value::as_f64).unwrap_or(0.);
        ensure!((-16.0..=16.).contains(&gain),"sky exposure in EV must lie in ±16");
        let width=s.int("backgroundWidth",2048)?;
        ensure!(matches!(width,2048|4096|8192),"sky backgroundWidth must be 2048, 4096 or 8192");
        let field=Dome::read(&bytes,&name,(width>=4096).then_some(width as usize))?;
        s["sourceDimensions"]=json!([field.src_w,field.src_h]);
        let data=field.encode(2f32.powf(gain as f32))?;
        s["projection"]=json!("equirectangular");
        ("sky",data)
    }else{
        let streamed=match s.get("stream"){
            None|Some(Value::Null)=>false,
            Some(v)=>v.as_bool().context("settings.stream must be true or false")?,
        };
        let (wav,report)=audio(bytes,&name,&s)?;
        if s.get("cue").is_none(){s["cue"]=json!(key)}
        if streamed{
            let info=crate::audio::stream::parse(&wav)?.context("invalid cooked stream")?.describe();
            s["stream"]=info;
        }else if let Some(obj)=s.as_object_mut(){
            obj.remove("stream");
        }
        s["audio"]=report;
        ("wav",wav)
    };
    surfaces::stage(root,p,key,&meta,format,&content,&s,a)
}

const W:usize=2048;
const H:usize=W/2;
struct Dome{
    src_w:usize,src_h:usize,
    data:Vec<[f32;4]>,
    background:Option<(usize,Vec<[f32;4]>)>,
}
impl Dome{
    fn new(w:usize,h:usize,detail_width:Option<usize>)->Self{
        Self{src_w:w,src_h:h,data:vec![[0.;4];W*H],
            background:detail_width.map(|bw|(bw,vec![[0.;4];bw*(bw/2)]))}
    }
    fn push(&mut self,x:usize,y:usize,r:f32,g:f32,b:f32){
        // Accumulate independently at both sizes so detail never changes
        // the base lighting, including on source widths such as 8196.
        if let Some((bw,fine))=self.background.as_mut(){
            let bw=*bw;
            let bh=bw/2;
            let idx=(y*bh/self.src_h)*bw+x*bw/self.src_w;
            Self::add(&mut fine[idx],r,g,b);
        }
        let idx=(y*H/self.src_h)*W+x*W/self.src_w;
        Self::add(&mut self.data[idx],r,g,b);
    }
    fn add(dst:&mut [f32;4],r:f32,g:f32,b:f32){
        for i in 0..3{
            let v=[r,g,b][i];
            if v.is_finite(){dst[i]+=v.clamp(0.,65504.)}
        }
        dst[3]+=1.;
    }
    fn read(b:&[u8],name:&str,detail_width:Option<usize>)->Result<Self>{
        let (w,h)=image::ImageReader::new(Cursor::new(b)).with_guessed_format()?.into_dimensions()?;
        ensure!((128..=16384).contains(&w)&&(64..=8192).contains(&h)&&w.abs_diff(h*2)<=(h/100).max(2),"expected a 2:1 lat-long sky, found {w}×{h}");
        if let Some(bw)=detail_width{
            ensure!(w as usize>=bw&&h as usize>=bw/2,"a {bw} background needs a source of at least {bw} by {}",bw/2);
        }
        if ext(name)=="exr"{
            use exr::prelude::*;
            let img=read().no_deep_data().largest_resolution_level()
                .rgba_channels(|size,_|Self::new(size.width(),size.height(),detail_width),
                    |dome,pos,(r,g,b,_):(f32,f32,f32,f32)|dome.push(pos.x(),pos.y(),r,g,b))
                .first_valid_layer().all_attributes().from_buffered(Cursor::new(b))?;
            let data=img.layer_data.channel_data.pixels;
            ensure!(data.src_w==w as usize&&data.src_h==h as usize,"inconsistent EXR layer size");
            Ok(data)
        }else{
            ensure!(w<=16384,"non-EXR maps must be at most 16384 pixels wide");
            let pixels=image::load_from_memory(b)?.into_rgb32f();
            let mut dome=Dome::new(w as usize,h as usize,detail_width);
            let hdr=ext(name)=="hdr";
            let channel=|v:f32|if hdr{v}else{v.powf(2.2)};
            for (x,y,p) in pixels.enumerate_pixels(){dome.push(x as usize,y as usize,channel(p[0]),channel(p[1]),channel(p[2]))}
            Ok(dome)
        }
    }
    /// Store a mip pyramid in a perceptual log encoding. Filter irradiance in
    /// linear light before quantizing, including the narrow highlights.
    fn encode(mut self,gain:f32)->Result<Vec<u8>>{
        use image::{ExtendedColorType,codecs::jpeg::JpegEncoder};
        let mut file=Vec::from(&b"DME1"[..]);
        let power=|v:f32|(((1.+v.max(0.)*512.).log2()/15.).clamp(0.,1.)*255.).round()as u8;
        let (w,h)=(self.src_w,self.src_h);
        if w<W||h<H{
            for y in 0..H{
                for x in 0..W{
                    if self.data[y*W+x][3]==0.{
                        let i=(y*h/H)*H/h;let j=(x*w/W)*W/w;
                        self.data[y*W+x]=self.data[i*W+j]
                    }
                }
            }
        }
        for p in &mut self.data{
            let n=p[3].max(1.);
            for v in &mut p[..3]{*v=(*v*gain/n).min(63.)}
        }
        let mut n=W;
        while n>=32{
            let mut rgb=Vec::with_capacity(n*n*3/2);
            for p in &self.data[..n*n/2]{rgb.extend(p[..3].iter().copied().map(power))}
            let mut part=Vec::new();
            JpegEncoder::new_with_quality(&mut part,96).encode(&rgb,n as u32,n as u32/2,ExtendedColorType::Rgb8)?;
            file.extend((part.len()as u32).to_le_bytes());
            file.extend(part);
            for y in 0..n/4{
                for x in 0..n/2{
                    let i=y*2*n+x*2;
                    for k in 0..3{
                        self.data[y*n/2+x][k]=(self.data[i][k]+self.data[i+1][k]+self.data[i+n][k]+self.data[i+n+1][k])*0.25;
                    }
                }
            }
            n/=2;
        }
        let Some((bw,fine))=self.background.take() else { return Ok(file) };
        let bh=bw/2;
        use art::backdrop::SOURCE;
        let mut rgb=Vec::with_capacity(bw*bh*3);
        for pixel in fine{
            ensure!(pixel[3]>0.,"incomplete sky background");
            for value in pixel[..3].iter().copied(){
                rgb.push(power((value*gain/pixel[3]).min(63.)));
            }
        }
        let mut combined=Vec::from(&SOURCE[..]);
        combined.extend((file.len()as u32).to_le_bytes());
        combined.extend(file);
        JpegEncoder::new_with_quality(&mut combined,96).encode(&rgb,bw as u32,bh as u32,ExtendedColorType::Rgb8)?;
        ensure!(combined.len()<=art::radiance::LIMIT,"sky source exceeds limit");
        Ok(combined)
    }
}

/// Decodes in a child process, so a decoder that panics on a damaged file fails the import only.
pub(crate) fn audio(raw:Vec<u8>,name:&str,s:&Value)->Result<(Vec<u8>,Value)>{crate::audio::isolated::memory(&raw,name,s)}
/// The decode itself. Only the audio child process calls it.
pub(crate) fn decode_audio(raw:Vec<u8>,name:&str,s:&Value)->Result<(Vec<u8>,Value)>{
    if let Some(flag)=s.get("stream").filter(|v|!v.is_null()){
        let want=flag.as_bool().context("settings.stream must be true or false")?;
        if want{
            return crate::audio::stream::cook_bytes(raw,&ext(name),s);
        }
    }
    use symphonia::core::{io::MediaSourceStream,probe::Hint,audio::SampleBuffer,errors::Error};
    let start=s.get("start").and_then(Value::as_f64).unwrap_or(0.);
    let seconds=s.get("seconds").and_then(Value::as_f64).unwrap_or(10.);
    let gain=s.get("gain").and_then(Value::as_f64).unwrap_or(1.)as f32;
    let fade=s.get("fade").and_then(Value::as_f64).unwrap_or(0.006);
    let mono=match s.get("mono"){
        None|Some(Value::Null)=>false,
        Some(v)=>v.as_bool().context("settings.mono must be true or false")?,
    };
    const MAX_PCM_BYTES:usize=1024*1024*1024;
    ensure!((0.0..=36_000.).contains(&start)&&(0.01..=36_000.).contains(&seconds)&&(0.0..=8.).contains(&gain)&&(0.0..=60.).contains(&fade),"invalid audio edit");
    let mut hint=Hint::new();hint.with_extension(&ext(name));
    crate::audio::stream::check_waves(&raw)?;
    let stream=MediaSourceStream::new(Box::new(Cursor::new(raw)),Default::default());
    let mut format=symphonia::default::get_probe().format(&hint,stream,&Default::default(),&Default::default())?.format;
    let track=format.default_track().context("no audio track")?;
    let id=track.id;
    let mut decoder=symphonia::default::get_codecs().make(&track.codec_params,&Default::default())?;
    let mut spec=None;
    let mut folder=None;
    let mut offset=0usize;
    let mut pcm=Vec::new();
    loop{
        let packet=match format.next_packet(){
            Ok(packet)=>packet,Err(Error::IoError(e)) if e.kind()==std::io::ErrorKind::UnexpectedEof=>break,Err(e)=>return Err(e.into())
        };
        if packet.track_id()!=id{continue}
        let data=decoder.decode(&packet)?;
        let cfg=*data.spec();
        ensure!(spec.is_none_or(|old|old==cfg),"sample rate changed within track");
        let ch=cfg.channels.count();let rate=cfg.rate as f64;
        ensure!((1..=8).contains(&ch)&&(8000.0..=96000.).contains(&rate)&&data.capacity()<=1_048_576,"unsupported recording format");
        if spec.is_none(){
            spec=Some(cfg);
            folder=Some(crate::audio::stream::FoldMap::new(cfg.channels,mono)?);
        }
        let map=folder.as_ref().unwrap();
        let out_ch=map.out_channels();
        let mut buf=SampleBuffer::<f32>::new(data.capacity()as u64,cfg);
        buf.copy_interleaved_ref(data);
        let start_frame=(start*rate).round()as usize;
        let end_frame=((start+seconds)*rate).round()as usize;
        let packet_frames=buf.samples().len()/ch;
        let a=start_frame.saturating_sub(offset);
        let b=end_frame.saturating_sub(offset).min(packet_frames);
        if a<b{
            let add_samples=(b-a).saturating_mul(out_ch);
            ensure!(pcm.len().saturating_add(add_samples).saturating_mul(2)<=MAX_PCM_BYTES,"audio selection empty or larger than 1 GiB");
            for f in a..b{
                let folded=map.fold(&buf.samples()[f*ch..(f+1)*ch]);
                pcm.extend_from_slice(&folded[..out_ch]);
            }
        }
        offset+=packet_frames;
        if end_frame<=offset{break}
    }
    let cfg=spec.context("empty recording")?;
    let src_ch=cfg.channels.count();
    let ch=folder.as_ref().unwrap().out_channels() as u16;
    let size=pcm.len()*2;
    ensure!(size>0&&size<=MAX_PCM_BYTES,"audio selection empty or larger than 1 GiB");
    let mut bytes=vec![];
    bytes.extend(b"RIFF");bytes.extend((36+size as u32).to_le_bytes());bytes.extend(b"WAVEfmt ");bytes.extend(16u32.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());bytes.extend(ch.to_le_bytes());bytes.extend(cfg.rate.to_le_bytes());bytes.extend((cfg.rate*ch as u32*2).to_le_bytes());
    bytes.extend((ch*2).to_le_bytes());bytes.extend(16u16.to_le_bytes());bytes.extend(b"data");bytes.extend((size as u32).to_le_bytes());
    let frames=pcm.len()/ch as usize;
    let ramp=(fade*cfg.rate as f64)as usize;
    let mut peak=0f32;
    for (i,sample) in pcm.into_iter().enumerate(){
        let at=i/ch as usize;
        let fade=if ramp==0{1.}else{at.min(frames-1-at).min(ramp) as f32/ramp as f32};
        let v=sample*gain*fade;
        ensure!(v.is_finite(),"non-finite audio sample");peak=peak.max(v.abs());
        bytes.extend(((v.clamp(-1.,1.)*32767.).round()as i16).to_le_bytes())
    }
    let mut report=json!({"channels":ch,"rate":cfg.rate,"frames":frames,"peakBeforeClipping":peak});
    if src_ch>2{
        report["sourceChannels"]=json!(src_ch);
        report["folded"]=json!(true);
    }
    Ok((bytes,report))
}
#[cfg(test)]
mod backdrop_validation {
    use super::*;
    use art::backdrop::{DETAIL, HEADER, SOURCE};
    use image::ExtendedColorType;
    use image::codecs::jpeg::JpegEncoder;

    fn image(w: u32, h: u32) -> Vec<u8> {
        let mut file = Vec::new();
        JpegEncoder::new(&mut file)
            .encode(&vec![100; (w * h * 3) as usize], w, h, ExtendedColorType::Rgb8)
            .unwrap();
        file
    }
    #[test]
    fn source_dimensions_must_support_the_selected_level() {
        let small = image(128, 64);
        assert!(Dome::read(&small,"small.jpg",None).is_ok());
        assert!(Dome::read(&small,"small.jpg",Some(4096)).is_err());
        assert!(Dome::read(&small,"small.jpg",Some(8192)).is_err());
        assert!(Dome::read(&image(176,96),"wide.jpg",None).is_err());
    }
    #[test]
    fn separate_packets_are_bounded_and_typed() {
        for n in [0, 1, u32::MAX] {
            let mut source = SOURCE.to_vec();
            source.extend(n.to_le_bytes());
            source.extend([0;32]);
            assert!(crate::radiance::package(&source,None).is_err());
        }
        let mut file = DETAIL.to_vec();
        file.resize(HEADER,0);
        for part in [vec![], vec![1;10], image(256,128)] {
            let mut packet = file.clone();
            packet.extend(part);
            assert!(art::backdrop::decode(&packet).is_err());
        }
    }
}
