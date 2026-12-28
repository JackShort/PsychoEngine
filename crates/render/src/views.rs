//! Several views of one committed frame.
//!
//! The first view keeps its state on the `Renderer` itself, so a frame with no
//! `views` option takes exactly the single-view path. Every further view owns
//! what is tied to a camera and a pixel grid: its targets, temporal history,
//! eye adaptation and froxel history. The scene extraction, sun cascades,
//! local shadow maps and probe update are done once and shared.
//!
//! There is one view uniform. A later view therefore writes its own values and
//! records into its own command buffer, submitted after the view before it.
use super::*;
use crate::lens::{Lens,MAX_VIEWS,place};

fn view_grid([dw,dh,rw,rh]:[u32;4], w:u32, h:u32) -> [u32;4] {
    let (w,h)=(w.max(8),h.max(8));
    let inner=|v:u32,drawn:u32,shown:u32| {
        let scale=drawn as f32/shown as f32;
        ((v as f32*scale) as u32).max(8).next_multiple_of(2).min(drawn)
    };
    [inner(w,dw,rw),inner(h,dh,rh),w,h]
}

#[test]
fn stereo_shares_the_committed_grid_and_jitter_period() {
    let full=tier_dims(1280,720,1.,crate::tier::Tier::Mobile,8192);
    assert_eq!(view_grid(full,1280,720),full);
    let eye=view_grid(full,640,720);
    assert_eq!(eye,[480,540,640,720]);
    assert_eq!(quality::tsr_jitter_phases(target_scale(eye)),16);
}

/// Everything a view after the first owns.
pub(super) struct Sub{
    pub(super) targets:Box<Targets>,frame:Box<Frame>,generation:u32,
    viewmodel_clip:Option<Mat4>,viewmodel_active:bool,
    exposure:Buffer,medium:medium::Grid,inject:[BindGroup;2],integrate:[BindGroup;2],
    /// Identifies the steady bindings these groups were built against.
    stamp:BindGroup,
}
impl Sub{
    pub(super) fn ensure_veil(&mut self,d:&Device,p:&Programs,r:&Persistent){
        self.targets.ensure_veil(d,p,r);
    }
    pub(super) fn ensure_glass(&mut self,d:&Device,p:&Programs){
        self.targets.ensure_glass(d,p);
    }
    pub(super) fn ensure_lens(&mut self,d:&Device,p:&Programs,u:&Buffer){
        self.targets.ensure_lens(d,p,u,&self.exposure);
    }
    pub(super) fn ensure_visbuffer(&mut self,d:&Device,p:&Programs,r:&Persistent){
        self.targets.ensure_visbuffer(d,p,r);
    }
    pub(super) fn rebind_models(&mut self,d:&Device,p:&Programs,r:&Persistent,vm_uniform:Option<&Buffer>){
        self.targets.rebind_models(d,p,r,vm_uniform);
    }
    pub(super) fn ensure_custom_gbuf(&mut self,d:&Device,p:&Programs,r:&Persistent,vm_uniform:Option<&Buffer>){
        self.targets.ensure_custom_gbuf(d,p,r,vm_uniform);
    }
    pub(super) fn ensure_viewmodel(&mut self,d:&Device){
        self.targets.ensure_viewmodel(d);
    }
    pub(super) fn dimensions(&self)->[u32;4]{self.targets.dimensions()}
    pub(super) fn scalable_bytes(&self)->usize{self.targets.scalable_bytes()}
    /// Images, fog history and adaptation state this view adds.
    pub(super) fn bytes(&self)->usize{
        let t=&self.targets;
        t.allocations().into_iter().chain(t.glossy.iter().flat_map(|g|g.images())).chain(t.viewmodel_depth.iter()).chain(t.particles.iter().flat_map(|v|v.images())).chain(t.signals.iter()).chain(&t.custom.images).map(|i|i.bytes).sum::<usize>()+t.clouds.bytes()+t.vis.as_ref().map_or(0,|v|v.bytes)+t.custom_gbuf.as_ref().map_or(0,|c|c.bytes)+self.medium.bytes+self.exposure.size()as usize
    }
}
pub(super) fn exposure_buffer(d:&Device)->Buffer{
    let mut init=[0u32;68];
    init[64]=1.0f32.to_bits();init[65]=1.0f32.to_bits();init[66]=0.18f32.to_bits();
    upload(d,"auto exposure histogram",w::BufferUsages::STORAGE|w::BufferUsages::COPY_DST|w::BufferUsages::COPY_SRC,&init)
}
/// What the first view computed for the whole frame and later views reuse.
pub(super) struct Shared{
    pub base:Frame,pub cut:bool,pub effects:bool,pub cluster_depth:bool,pub history:usize,
    pub weather:Vec4,pub stereo:bool,
}
impl Renderer{
    fn sub(&mut self,project:&world::Project,dim:[u32;4])->Sub{
        let d=&self.device;
        let mut exposure=exposure_buffer(d);
        let mut medium=medium::Grid::new(d,project,self.tier.froxels());
        // Build this view's groups against its own adaptation and fog history.
        std::mem::swap(&mut self.steady.exposure,&mut exposure);
        std::mem::swap(&mut self.steady.medium,&mut medium);
        let (p,r)=(&self.program,&self.steady);
        let targets=Targets::new(d,p,r,dim,self.frame.uses_lens());
        let inject=r.medium.bind_inject(d,&p.medium,&r.uniform,&r.transport,&r.shadow,&r.local,r.sky_shadow_view(),&p.shadow_filter,&p.sampler,&p.tile);
        let integrate=r.medium.bind_integrate(d,&p.medium_integrate,&r.uniform);
        std::mem::swap(&mut self.steady.exposure,&mut exposure);
        std::mem::swap(&mut self.steady.medium,&mut medium);
        Sub{targets,frame:Default::default(),generation:0,viewmodel_clip:None,viewmodel_active:false,exposure,medium,inject,integrate,stamp:self.bind.gi[0].clone()}
    }
    pub(super) fn rebind_subs(&mut self){
        if self.subs.is_empty(){return}
        let mut subs=std::mem::take(&mut self.subs);
        let vm_u=self.bind.viewmodel_uniform();
        for sub in &mut subs{
            std::mem::swap(&mut self.steady.exposure,&mut sub.exposure);
            std::mem::swap(&mut self.steady.medium,&mut sub.medium);
            let (d,p,r)=(&self.device,&self.program,&self.steady);
            sub.targets.rebind_steady(d,p,r,vm_u);
            sub.inject=r.medium.bind_inject(d,&p.medium,&r.uniform,&r.transport,&r.shadow,&r.local,r.sky_shadow_view(),&p.shadow_filter,&p.sampler,&p.tile);
            sub.stamp=self.bind.gi[0].clone();
            std::mem::swap(&mut self.steady.exposure,&mut sub.exposure);
            std::mem::swap(&mut self.steady.medium,&mut sub.medium);
        }
        self.subs=subs;
    }
    /// Size every view's targets for this layout. No lenses restores the
    /// single full view.
    pub(super) fn arrange(&mut self,project:&world::Project,lenses:&[Lens],scale:f32)->Result<(),String>{
        if lenses.len()>MAX_VIEWS{return Err(format!("at most {MAX_VIEWS} views"))}
        if !lenses.is_empty()&&self.film.is_some(){return Err("views require a live presentation".into())}
        for lens in lenses{lens.check()?}
        let display=[self.config.width,self.config.height];
        let resolve=resolve_dims(display,self.resolve);
        let full=[[0.,0.,1.,1.]];
        let rects=if lenses.is_empty(){&full[..]}else{&[]};
        let rects=rects.iter().copied().chain(lenses.iter().map(|l|l.rect)).collect::<Vec<_>>();
        let ports=rects.iter().map(|r|place(*r,display)).collect::<Vec<_>>();
        if ports.iter().any(|p|p[2]<8||p[3]<8){return Err("a view covers at least 8 by 8 display pixels".into())}
        let max_dim=self.device.limits().max_texture_dimension_2d;
        // Respect the tier budget once across the complete display. Each
        // view gets its share of that grid, including the final even edges.
        let grid=tier_dims(resolve[0],resolve[1],scale,self.tier,max_dim);
        let sizes=rects.iter().map(|r|{
            let [_,_,w,h]=place(*r,resolve);
            view_grid(grid, w, h)
        }).collect::<Vec<_>>();
        if sizes[0]!=self.targets.dimensions(){
            self.targets=Targets::new(&self.device,&self.program,&self.steady,sizes[0],self.frame.uses_lens());
            self.resize_native_plugins();
            self.generation=0;
            self.viewmodel_clip=None;
        }
        self.subs.truncate(sizes.len()-1);
        for (k,&size) in sizes.iter().enumerate().skip(1){
            let stale=self.subs.get(k-1).is_none_or(|s|s.targets.dimensions()!=size||s.stamp!=self.bind.gi[0]||s.targets.custom_generation!=self.program.custom.generation());
            if stale{
                let sub=self.sub(project,size);
                if k-1<self.subs.len(){self.subs[k-1]=sub}else{self.subs.push(sub)}
            }
        }
        self.ports=if lenses.is_empty(){vec![]}else{ports};
        Ok(())
    }
    /// Every camera of the frame, for the one scene extraction they share.
    /// Later views and active RTT cameras are placed without subpixel jitter,
    /// which the visibility margins cover.
    pub(super) fn sights(
        &self,
        first: View,
        lenses: &[Lens],
        extra: &[View],
    ) -> Vec<View> {
        let mut all = Vec::with_capacity(1 + self.subs.len() + extra.len());
        all.push(first);
        for (lens, sub) in lenses.iter().skip(1).zip(&self.subs) {
            let size = sub.targets.dimensions();
            let optic = lens.optic(size[0] as f32, size[1] as f32);
            all.push(View {
                eye: Vec3::from_array(lens.eye),
                clip: optic.proj * optic.view,
                px: optic.px,
                compact: self.compact,
            });
        }
        all.extend_from_slice(extra);
        all
    }
    /// Draw the full-screen output triangle into this view's part of the display.
    pub(super) fn present(&self,e:&mut w::CommandEncoder,name:&str,p:&RenderPipeline,bindings:&BindGroup,display:&w::TextureView,k:usize,
                          timestamp_writes:Option<w::RenderPassTimestampWrites<'_>>){
        let Some(&[x,y,width,height])=self.ports.get(k)else{return quad(e,name,p,bindings,display,timestamp_writes)};
        let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{label:Some(name),timestamp_writes,color_attachments:&[attach(display,k>0)],..Default::default()});
        pass.set_viewport(x as f32,y as f32,width as f32,height as f32,0.,1.);
        pass.set_scissor_rect(x,y,width,height);
        pass.set_pipeline(p);pass.set_bind_group(0,bindings,&[]);pass.draw(0..3,0..1)
    }
    /// Record every view after the first. Returns the encoder that holds the
    /// last view, for the interface and the timer to finish.
    pub(super) fn follow(&mut self,game:&Game,camera:&Camera,lenses:&[Lens],shared:Shared,display:&w::TextureView,
                         mut commands:w::CommandEncoder)->JsResult<w::CommandEncoder>{
        let mut subs=std::mem::take(&mut self.subs);
        let alpha=camera.alpha.clamp(0.,1.);
        let mut outcome=Ok(());
        for (n,(sub,lens)) in subs.iter_mut().zip(&lenses[1..]).enumerate(){
            // The uniform and the cull counters are single buffers. Flush the
            // view that used them before writing this view's values.
            {let lists=self.reel.end(commands);self.presentation.submit(||self.queue.submit(lists));}
            commands=self.device.create_command_encoder(&w::CommandEncoderDescriptor{label:Some("valley frame view")});
            let size=sub.targets.dimensions();let (width,height)=(size[0]as f32,size[1]as f32);
            let last=crate::lens::settle(&sub.frame,shared.base.origin);
            let eye=Vec3::from_array(lens.eye);let focus=Vec3::from_array(lens.target);
            let delta=last.eye.truncate().distance(eye);
            let reset=shared.cut||lens.cut||sub.generation==0||delta>8.;
            if reset{sub.generation=0}
            let optic=lens.optic(width,height);
            let scale=target_scale(size);
            let phases=quality::tsr_jitter_phases(scale);
            let jitter=if self.anti_aliasing.temporal()&&camera.jitter&&camera.debug==0{halton(sub.generation%phases+1)*vec2(2./width,2./height)}else{Vec2::ZERO};
            let clip=tr(jitter.x,jitter.y,0.)*optic.proj*optic.view;
            let (inv_clip,camera_dir)=crate::lens::inverse_clip_reverse_z(optic.view,optic.proj,jitter,eye,optic.near,optic.far);
            let clip_changed=(last.clip_planes.x-optic.near).abs()>1e-6||(last.clip_planes.y-optic.far).abs()>1e-4;
            let mut f=shared.base;
            f.optics=match self.optics.map(|o|o.compile(lens.vertical().clamp(5.,155.),size[3]as f32)){
                Some(Ok(v))=>v,
                Some(Err(e))=>{outcome=Err(err(e));break}
                None=>Vec4::ZERO,
            };
            f.prev_eye=if reset{eye.extend(0.)}else{last.eye.truncate().extend(last.air_counts[2] as f32)};
            f.clip=clip;f.previous=if reset{clip}else{last.clip};f.inv_clip=inv_clip;
            f.eye=eye.extend(camera.seconds);
            f.view=focus.extend(if reset{camera.seconds}else{last.eye.w});
            f.screen=vec4(width,height,size[2]as f32,size[3]as f32);
            f.lens=vec4(optic.px,jitter.x,jitter.y,scale);
            f.settings[1]=reset as u32;f.motion_ctrl.w=settling(sub.generation,8);
            f.aux=vec4(camera.focus,(clip_changed||delta>0.25||focus.distance(last.view.truncate())>0.35)as u32 as f32,last.lens.y,last.lens.z);
            f.clip_planes=vec4(optic.near,optic.far,optic.near.recip(),optic.far.recip());
            f.camera_dir=camera_dir.extend(optic.directed as u32 as f32);
            f.air_counts[2]=0;f.air_counts[3]=0;
            f.air_reach=vec4(0.,last.air_reach.x,0.,0.);
            sub.medium.setup(&mut f);
            let r=&mut self.steady;
            // Weather sprites wrap around each eye and sort toward it.
            let view=View{eye,clip,px:optic.px,compact:self.compact};
            r.fx.prepare(&self.queue,&game.run.state,view,camera.seconds,alpha,shared.weather.x,shared.weather.z,f.storm.x,shared.effects,true);
            if self.quality.anti_aliasing.temporal()&&r.fx.airborne(){sub.targets.ensure_particles(&self.device,&self.program,&r.uniform,&r.closing,&sub.exposure);}
            r.world.rewind(&self.queue);
            self.queue.write(&r.uniform,0,bytemuck::bytes_of(&f));
            let vm_enabled=crate::lens::viewmodel_enabled(n+1,lens.viewmodel,camera.viewmodel,shared.stereo);
            let has_vm_draws=r.world.visuals.as_ref().is_some_and(|v|v.has_viewmodel_draws());
            if vm_enabled && has_vm_draws && let Some(vm_bind)=self.bind.visuals.as_ref().and_then(|v|v.viewmodel.as_deref()){
                sub.ensure_viewmodel(&self.device);
                if !matches!(f.settings[2],4|12)&&r.world.visuals.as_ref().is_some_and(|v|v.has_viewmodel_custom_gbuf_draws()){
                    sub.ensure_custom_gbuf(&self.device,&self.program,r,Some(&vm_bind.uniform));
                }
                let (vm_proj,vm_px,vm_near,vm_far)=crate::lens::viewmodel_projection(lens.vertical(),lens.tangents,lens.viewmodel_fov,lens.viewmodel_near_meters,width,height);
                let (mut vm_frame,vm_clip)=build_viewmodel_frame(&f,optic.view,vm_proj,vm_px,vm_near,vm_far,jitter,eye,reset,sub.viewmodel_clip.map(|m|crate::lens::settle_clip(m,f.origin-sub.frame.origin)));
                if vm_frame.occlusion_range.w>0.&&!sub.targets.hold_glossy(&self.device,&self.program,r,&vm_bind.uniform){vm_frame.occlusion_range.w=0.;}
                self.queue.write_buffer(&vm_bind.uniform,0,bytemuck::bytes_of(&vm_frame));
                sub.viewmodel_clip=Some(vm_clip);
                sub.viewmodel_active=true;
            }else{
                sub.viewmodel_clip=None;
                sub.viewmodel_active=false;
            }
            let mut journal=Journal::default();
            self.enter(sub,&mut f);
            self.prepare_native_plugins(game,camera.seconds,0.,game.run.state.tick,alpha,reset,shared.cut,false,false,&[]);
            self.record(&mut commands,shared.history,true,Some(display),shared.cluster_depth,&mut journal,n+1);
            if self.frame.settings[2]==0{self.finish(&mut commands,shared.history,display,&mut journal,n+1);}
            self.enter(sub,&mut f);
            *sub.frame=f;sub.generation+=1;
        }
        self.subs=subs;
        outcome.map(|()|commands)
    }
    /// Exchange the active view state with a later view's. Calling it twice restores the first view.
    fn enter(&mut self,sub:&mut Sub,frame:&mut Frame){
        std::mem::swap(&mut self.targets,&mut sub.targets);
        std::mem::swap(&mut *self.frame,frame);
        std::mem::swap(&mut self.bind.medium,&mut sub.inject);
        std::mem::swap(&mut self.bind.medium_integrate,&mut sub.integrate);
        std::mem::swap(&mut self.steady.medium,&mut sub.medium);
        std::mem::swap(&mut self.steady.exposure,&mut sub.exposure);
        std::mem::swap(&mut self.viewmodel_active,&mut sub.viewmodel_active);
    }
    pub(super) fn view_targets(&self,k:usize)->JsResult<&Targets>{
        if k==0{Ok(&self.targets)}else{self.subs.get(k-1).map(|s|&*s.targets).ok_or_else(||err("no such view"))}
    }
}
#[wasm_bindgen]
impl Renderer{
    /// Display rectangles and internal sizes of the views drawn last.
    #[wasm_bindgen(js_name=viewLayout)]
    pub fn view_layout(&self)->String{
        let full=[0,0,self.config.width,self.config.height];
        let views=(0..=self.subs.len()).map(|k|json!({
            "port":self.ports.get(k).unwrap_or(&full),
            "internal":self.view_targets(k).map(|t|t.dimensions()).unwrap_or_default(),
            "generation":if k==0{self.generation}else{self.subs[k-1].generation},
        })).collect::<Vec<_>>();
        json!({"views":views,"split":!self.ports.is_empty(),"display":[self.config.width,self.config.height]}).to_string()
    }
    /// The opaque scene-linear image of one view, or with `resolved` its
    /// temporally filtered image, as RGB floats at that view's own size.
    #[wasm_bindgen(js_name=viewPixels)]
    pub async fn view_pixels(&self,view:u32,resolved:bool)->JsResult<Vec<f32>>{
        let targets=self.view_targets(view as usize)?;
        if self.frames==0||self.film.is_some(){return Err(err("expected a presented game frame"))}
        let image=match (resolved,view){(false,_)=>&targets.color,(true,0)=>self.shown_image(),(true,_)=>&targets.history[targets.shown.get()]};
        let data=self.hdr_region(image,0,0,image.width,image.height).await?;
        Ok(rgb16(&data,image.width,image.height))
    }
}
