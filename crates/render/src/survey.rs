//! Observation-only WebGPU coverage. Reuse the committed geometry, transforms,
//! exact alpha tests and indirect lists. No second simulation or camera change.
use super::*;
#[cfg(target_arch="wasm32")]
use w::BufferUsages as Usage;
pub(super) struct Survey{
    width:u32,height:u32,ids:Image,unused:Image,z:Image,reduce:ComputePipeline,
    demand:opaque::Demand,signals:opaque::Maps,
}
impl Survey{
    fn new(d:&Device,width:u32,height:u32,demand:opaque::Demand)->Self{
        let kernel=shader(d,"subject coverage",world::wgsl!("shaders/survey.wgsl"),false);
        Self{width,height,ids:Image::new(d,"coverage IDs",width,height,HDR),unused:Image::new(d,"coverage auxiliary",width,height,HDR),
            demand,signals:demand.allocate(d,width,height),
            z:Image::new(d,"coverage depth",width,height,DEPTH),reduce:cs(d,&kernel,"count_pixels")}
    }
    pub(super) fn bytes(&self)->usize{self.ids.bytes+self.unused.bytes+self.z.bytes+self.signals.iter().map(|image|image.bytes).sum::<usize>()}
}
#[wasm_bindgen]
impl Renderer{
    pub fn release_survey(&mut self){self.survey=None;}
    /// The promise owns only a staging buffer. A later draw can proceed
    /// immediately even when mapAsync completes several frames afterwards.
    #[cfg(target_arch="wasm32")]
    pub fn survey(&mut self,requests:&str)->JsResult<js_sys::Promise>{
        let probes:Vec<(u32,[f32;3])>=world::parse_json(requests).map_err(err)?;
        if self.frames==0||probes.is_empty()||probes.len()>256||probes.iter().any(|(tag,p)|*tag==0||*tag>0xffffff||p.iter().any(|x|!x.is_finite())){
            return Err(err("survey requires 1 to 256 positive 24-bit tags and world positions after a draw"))
        }
        let [width,height,_,_]=self.targets.dimensions();
        let d=&self.device;
        let demand=self.program.signals;
        if self.survey.as_ref().is_none_or(|v|v.width!=width||v.height!=height||v.demand!=demand){
            self.survey=Some(Survey::new(d,width,height,demand));
        }
        let v=self.survey.as_ref().unwrap();
        let frame=self.frames;let f=*self.frame;
        let mut requests=vec![];let mut metrics=vec![];
        let size=vec2(width as f32,height as f32);
        for (tag,p) in probes{
            let clip=f.clip*Vec3::from_array(p).extend(1.);
            let ndc=clip.truncate()/clip.w.abs().max(1e-7);
            let point=(ndc.truncate()*vec2(0.5,-0.5)+Vec2::splat(0.5))*size;
            let on_screen=clip.w>0.&&(0.0..=1.).contains(&ndc.z)&&point.cmpge(Vec2::ZERO).all()&&point.cmplt(size).all();
            let (x,y)=if on_screen{(point.x as u32,point.y as u32)}else{(u32::MAX,u32::MAX)};
            requests.push([tag,x,y,0]);
            metrics.push(json!({"tag":tag,"projected":on_screen.then(||point.to_array()),"normalizedDepth":on_screen.then_some(ndc.z),
                "distance":Vec3::from_array(p).distance(f.eye.truncate())}));
        }
        let args=upload(d,"survey points",Usage::STORAGE,&requests);
        let len=requests.len()*32;
        let sums=empty(d,"survey stats",Usage::STORAGE|Usage::COPY_SRC,len);
        let read=self.staging(len);
        let bindings=group(d,&v.reduce,&[tex(1,&v.ids.view),tex(2,&v.z.view),buf(3,&args),buf(4,&sums)]);
        let mut e=d.create_command_encoder(&w::CommandEncoderDescriptor{label:Some("per-frame visibility diagnostic")});
        {
            // ID pipelines declare the complete forward layout, including
            // optional tile feedback, normals and indirect light. Never
            // overwrite the scene's own signals while inspecting a frame.
            let mut colors=opaque::forward_attachments(&v.ids,&v.unused,&v.signals,false,false,false);
            for a in colors[1..].iter_mut().flatten(){a.ops.store=w::StoreOp::Discard;}
            let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{label:Some("opaque and masked subject coverage"),
                color_attachments:&colors[..demand.formats().len()],depth_stencil_attachment:z_attach_scene(&v.z.view),..Default::default()});
            self.record_coverage(&mut pass,true,crate::behind::Share::All,false);
        }
        dispatch(&mut e,"subject coverage reduction",&v.reduce,&bindings,width.div_ceil(8),height.div_ceil(8),None);
        e.copy_buffer_to_buffer(&sums,0,&read,0,len as u64);
        self.queue.submit([e.finish()]);
        Ok(wasm_bindgen_futures::future_to_promise(async move{
            let bytes=mapped(&read).await?;
            for ((row,raw),q) in metrics.iter_mut().zip(bytes.chunks_exact(32)).zip(requests){
                let u=|i:usize|u32::from_le_bytes(raw[i*4..i*4+4].try_into().unwrap());
                let count=u(0);
                row["pixels"]=json!(count);
                row["bounds"]=json!((count>0).then(||[width-u(1),height-u(2),u(3),u(4)]));
                if u(7)==1{
                    let z=f32::from_bits(u(6));
                    let xy=(vec2(q[1] as f32,q[2] as f32)+Vec2::splat(0.5))/size*2.-Vec2::ONE;
                    let w=f.inv_clip*vec4(xy.x,-xy.y,z,1.);
                    row["centerTag"]=json!(u(5));
                    // Reverse-Z clears to zero and gets larger toward the eye.
                    row["surfaceMetres"]=json!((z>0.&&w.w>0.).then(||(w.truncate()/w.w).distance(f.eye.truncate())));
                    row["obstructed"]=json!(u(5)!=0&&u(5)!=q[0]&&z>row["normalizedDepth"].as_f64().unwrap_or(0.) as f32+1e-6);
                }
            }
            Ok(JsValue::from_str(&json!({"frame":frame,"width":width,"height":height,"rows":metrics}).to_string()))
        }))
    }
}
