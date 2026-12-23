//! Pipelines that a game opens without and may still draw with. They compile
//! behind the running game, and `admit_kinds` creates one a frame needs first.
//!
//! A level can also need every surface pipeline anew, because its materials
//! are the first to stream tiles. Compiling them takes up to a minute in a
//! browser, and the frame that draws with one waits for it. The game therefore
//! goes on with the `Group` it has, and takes the wider one when it is done.
use super::*;
use crate::clouds::CloudPipelines;

/// Whether an environment opens with volumetric clouds, or could ever have them.
pub(super) fn cloudy(project:&world::Project,ever:bool)->bool{
    let env=&project.game.environment;
    let mut weather=world::climate::Weather::from(env);
    if ever{weather.clouds=1.;weather.cloud_density=Some(1.);}
    world::climate::ResolvedClouds::resolve(env,&weather).active
}

/// What this game could draw with after its first frame. A game with levels
/// brings models this world does not have.
pub(super) fn possible(project:&world::Project,switching:bool)->Kinds{
    if switching{return Kinds::ALL}
    let mut kinds=Kinds::default();
    // Any model can fade.
    kinds.add(Kind::Blend,true);
    kinds.add(Kind::ViewmodelBlend,true);
    kinds.add(Kind::Clouds,cloudy(project,true));
    kinds
}

/// The kind to compile next: one that a level waits for, if there is one.
fn next(left:Kinds,first:Kinds)->Option<Kind>{left.shared(first).iter().next().or(left.iter().next())}

enum Made{Surface(RenderPipeline),Clouds(CloudPipelines)}
fn make(d:&Device,module:&w::ShaderModule,kind:Kind,formats:&[TextureFormat],forward:ForwardFeatures)->Made{
    if kind==Kind::Clouds{return Made::Clouds(CloudPipelines::new(d))}
    Made::Surface(kind_pipeline(d,module,kind,formats,forward))
}

/// One thread that compiles the kinds left over, one after another.
#[cfg(not(target_arch="wasm32"))]
pub(super) struct Later{
    module:w::ShaderModule,
    ready:std::sync::mpsc::Receiver<(Kind,Made)>,
    stop:Arc<std::sync::atomic::AtomicBool>,
    /// The kinds that the next level opens with.
    first:Arc<std::sync::atomic::AtomicU8>,
    thread:Option<std::thread::JoinHandle<()>>,
}
#[cfg(not(target_arch="wasm32"))]
impl Later{
    fn start(d:&Device,p:&Programs,kinds:Kinds,first:Kinds)->Option<Self>{
        let (send,ready)=std::sync::mpsc::channel();
        let stop=Arc::new(std::sync::atomic::AtomicBool::new(false));
        let first=Arc::new(std::sync::atomic::AtomicU8::new(first.bits()));
        let (d,module,forward,formats,halt,ahead)=(d.clone(),p.lighting.clone(),p.forward,p.signals.formats().to_vec(),stop.clone(),first.clone());
        // Shader translation recurses deeply in unoptimized builds.
        let thread=std::thread::Builder::new().name("later pipelines".into()).stack_size(16<<20).spawn(move||{
            let mut left=kinds;
            while let Some(kind)=next(left,Kinds::from_bits(ahead.load(std::sync::atomic::Ordering::Relaxed))){
                left=left.without(Kinds::one(kind));
                if halt.load(std::sync::atomic::Ordering::Relaxed){return}
                // One that fails is created again by the frame that needs it.
                if let (made,None)=crate::ray_query::caught(&d,||make(&d,&module,kind,&formats,forward))
                    &&send.send((kind,made)).is_err(){return}
            }
        }).ok()?;
        Some(Self{module:p.lighting.clone(),ready,stop,first,thread:Some(thread)})
    }
    fn done(&self)->bool{self.thread.as_ref().is_none_or(|t|t.is_finished())}
    /// A driver that is inside one pipeline for `time`.
    #[cfg(all(test,windows))]
    pub(super) fn slow(p:&Programs,time:std::time::Duration)->Self{
        let (_,ready)=std::sync::mpsc::channel();
        Self{module:p.lighting.clone(),ready,stop:Default::default(),first:Default::default(),thread:Some(std::thread::spawn(move||std::thread::sleep(time)))}
    }
}
#[cfg(not(target_arch="wasm32"))]
impl Drop for Later{
    /// A driver must not be left compiling while the process ends.
    fn drop(&mut self){
        self.stop.store(true,std::sync::atomic::Ordering::Relaxed);
        if let Some(thread)=self.thread.take(){let _=thread.join();}
    }
}

/// Everything a surface group with more signals is compiled from.
pub(super) struct Group{
    signals:opaque::Demand,
    /// The module in use when this group began. Another one means that the
    /// surface pipelines were rebuilt meanwhile, and this group is out of date.
    from:w::ShaderModule,
    models:bool,graph:Option<world::graphics::Graph>,forward:ForwardFeatures,detail:bool,rtt:bool,
    kinds:Kinds,resolve:bool,
    masters:Option<custom_pipelines::PreparedReconcile>,
}
type Compiled=(SurfacePrograms,Option<custom_pipelines::CompileBatchOutput>);
impl Group{
    fn compile(&self,d:&Device)->Compiled{
        (SurfacePrograms::new(d,self.models,self.graph.as_ref(),self.signals,self.forward,self.detail,self.rtt,self.kinds,self.resolve),
            self.masters.as_ref().map(|m|m.compile(d)))
    }
}

/// A group that a thread compiles.
#[cfg(not(target_arch="wasm32"))]
pub(super) struct Behind{group:Arc<Group>,stop:Arc<std::sync::atomic::AtomicBool>,thread:Option<std::thread::JoinHandle<Option<Compiled>>>}
#[cfg(not(target_arch="wasm32"))]
impl Behind{
    fn start(d:&Device,group:Group)->Option<Self>{
        let (group,stop)=(Arc::new(group),Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let (d,own,halt)=(d.clone(),group.clone(),stop.clone());
        // Shader translation recurses deeply in unoptimized builds.
        let thread=std::thread::Builder::new().name("surface pipelines".into()).stack_size(16<<20).spawn(move||{
            let (made,failure)=crate::ray_query::caught(&d,||crate::pipeline_batch::together_behind(&d,&halt,||own.compile(&d)));
            made.filter(|_|failure.is_none())
        }).ok()?;
        Some(Self{group,stop,thread:Some(thread)})
    }
    fn stop(&self){self.stop.store(true,std::sync::atomic::Ordering::Relaxed)}
    fn done(&self)->bool{self.thread.as_ref().is_none_or(|t|t.is_finished())}
    fn take(mut self)->(Arc<Group>,Option<Compiled>){
        let made=self.thread.take().and_then(|t|t.join().ok()).flatten();
        (self.group.clone(),made)
    }
}
#[cfg(not(target_arch="wasm32"))]
impl Drop for Behind{
    /// A driver must not be left compiling while the process ends.
    fn drop(&mut self){
        self.stop();
        if let Some(thread)=self.thread.take(){let _=thread.join();}
    }
}

/// What outlives a renderer: its device and the pipelines a driver still
/// compiles for it. Dropping this waits for them, which can take seconds.
#[cfg(not(target_arch="wasm32"))]
pub struct Leftover{_later:Option<Later>,_behind:Option<Behind>,_device:Device}

impl Targets{
    /// Follow the signals of the surface group. Tile feedback is an image of
    /// its own, so the history and depth of a running game stay. Returns
    /// whether that was enough.
    fn add_feedback(&mut self,d:&Device,signals:&opaque::Demand)->bool{
        let s=&self.signals;
        let rest=[s.normals.is_some(),s.ids.is_some(),s.material_ids.is_some(),s.scatter.is_some(),s.indirect.is_some()]
            ==[signals.normals,signals.ids,signals.material_ids,signals.scatter,signals.indirect];
        if rest&&signals.feedback&&s.feedback.is_none(){
            self.signals.feedback=opaque::Demand{feedback:true,..Default::default()}.allocate(d,self.color.width,self.color.height).feedback;
        }
        rest
    }
}

impl Renderer{
    /// Whether a picture may show materials coarser than they are for a
    /// moment. Films, captures and previews wait for the pipelines instead.
    pub(super) fn live(&self)->bool{self.film.is_none()&&!self.whole&&self.output.is_some()}
    /// Take what this renderer would wait for when it is dropped, and call it off.
    #[cfg(not(target_arch="wasm32"))]
    pub fn leave(&mut self)->Leftover{
        let (later,behind)=(self.later.take(),self.behind.take());
        if let Some(later)=&later{later.stop.store(true,std::sync::atomic::Ordering::Relaxed);}
        if let Some(behind)=&behind{behind.stop();}
        Leftover{_later:later,_behind:behind,_device:self.device.clone()}
    }
    /// The signals that this world needs and the surface group lacks.
    pub(super) fn outgrown(&self)->Option<opaque::Demand>{
        let p=&self.program;
        let held=!self.compact&&self.steady.materials.tiles.active();
        let next=p.signals.with_indirect(false).with_feedback(p.signals.feedback||held).with_indirect(!self.compact);
        (next.feedback&&!p.signals.feedback).then_some(next)
    }
    fn wider(&self)->Option<Group>{
        let signals=self.outgrown()?;
        let p=&self.program;
        let graph=p.graph.spec.clone();
        let env=custom_pipelines::ForwardEnvKey::new(signals,p.forward,p.detail,p.rtt,p.surface.ray_queries,graphics::graph_materials_digest(graph.as_ref()));
        Some(Group{signals,from:p.lighting.clone(),models:p.visuals.is_some(),forward:p.forward,detail:p.detail,rtt:p.rtt,
            kinds:p.held(),resolve:p.custom.deferred_opaque_masters()>0||p.surface.custom_resolve_ready(),
            masters:p.custom.ahead(graph.as_ref(),env),graph})
    }
    /// Whether nothing else has changed or added surface pipelines since.
    fn fits(&self,group:&Group)->bool{
        let p=&self.program;
        group.from==p.lighting&&self.outgrown()==Some(group.signals)&&p.held().without(group.kinds).is_empty()
            &&(group.resolve||!p.surface.custom_resolve_ready())
    }
    /// Draw with the wider group from the next frame on.
    fn widen(&mut self,signals:opaque::Demand,(surface,masters):Compiled){
        let p=&mut self.program;
        p.signals=signals;
        p.surface=surface;
        if let Some(masters)=masters{p.custom.keep(masters);}
        let env=p.env_key();
        p.custom.reconcile_env(&self.device,p.graph.spec.as_ref(),env);
        self.bind=SteadyBindings::new(&self.device,&self.program,&self.steady,self.water_records_buffer());
        if self.targets.add_feedback(&self.device,&signals){
            self.targets.rebind_steady(&self.device,&self.program,&self.steady,self.bind.viewmodel_uniform());
            if self.subs.iter_mut().all(|s|s.targets.add_feedback(&self.device,&signals)){self.rebind_subs();}
        }else{
            self.targets=Targets::new(&self.device,&self.program,&self.steady,self.targets.dimensions(),self.frame.uses_lens());
            self.resize_native_plugins();
            self.generation=0;
            self.viewmodel_clip=None;
        }
        if let Some(film)=&mut self.film{film.rebind(&self.device,&self.targets);}
        self.invalidate_live_inspector();
    }
    /// Compile what the world needs now, and wait for it.
    pub(super) fn widen_now(&mut self)->JsResult<()>{
        let Some(group)=self.wider() else{return Ok(())};
        #[cfg(not(target_arch="wasm32"))]
        let made=self.compile_now(&self.device,||group.compile(&self.device))?;
        #[cfg(target_arch="wasm32")]
        let made=group.compile(&self.device);
        self.widen(group.signals,made);
        Ok(())
    }
    /// The same behind the game. True while there is a group to wait for.
    #[cfg(not(target_arch="wasm32"))]
    fn widen_later(&mut self)->JsResult<bool>{
        if let Some(behind)=&self.behind{
            if !self.fits(&behind.group){behind.stop()}
            // The other thread holds the module that this group replaces.
            if !behind.done()||self.later.as_ref().is_some_and(|l|!l.done()){return Ok(true)}
            self.later=None;
            let (group,made)=self.behind.take().unwrap().take();
            if self.fits(&group){
                match made{
                    Some(made)=>self.widen(group.signals,made),
                    // Once more, for the error and the next backend.
                    None=>self.widen_now()?,
                }
            }
        }
        let Some(group)=self.wider() else{return Ok(false)};
        if let Some(later)=&self.later{later.stop.store(true,std::sync::atomic::Ordering::Relaxed);}
        self.behind=Behind::start(&self.device,group);
        if self.behind.is_none(){self.widen_now()?}
        Ok(self.behind.is_some())
    }
    /// Kinds this game may need and has not compiled.
    fn missing(&self)->Kinds{
        let p=&self.program;
        let mut held=p.held();
        held.add(Kind::Clouds,p.clouds.ready());
        held.add(Kind::ViewmodelBlend,!self.switching&&!self.steady.world.visuals.as_ref().is_some_and(|v|v.has_any_viewmodel()));
        if p.visuals.is_none(){held=held.union(Kinds::MODELS)}
        self.possible.without(held)
    }
    fn store(&mut self,kind:Kind,made:Made){
        match made{
            Made::Surface(pipeline)=>self.program.surface.kinds[kind as usize]=Some(pipeline),
            Made::Clouds(clouds)=>self.program.clouds.set(clouds),
        }
    }
    pub(super) fn rebind_kinds(&mut self){
        self.bind=SteadyBindings::new(&self.device,&self.program,&self.steady,self.water_records_buffer());
        self.targets.rebind_steady(&self.device,&self.program,&self.steady,self.bind.viewmodel_uniform());
        self.rebind_subs();
        self.invalidate_live_inspector();
    }
    /// What a level opens with and this game has yet to compile. The game asks
    /// once a level is on its way, so these go before the others.
    pub fn level_pipelines(&mut self,game:&Game,id:&str,manifest_text:&str)->u32{
        let missing=self.missing();
        if missing.is_empty()||!self.live(){return 0}
        // A level that does not fit fails where it is prepared.
        let Ok(manifest)=world::parse_json::<Manifest>(manifest_text) else{return 0};
        let own;
        let project=if game.project.scene.scene==id{&game.project}else{
            let Ok(project)=game.run.level_presentation(id) else{return 0};
            own=project;&own
        };
        let mut kinds=crate::surfaces::opening(&manifest,project);
        kinds.add(Kind::Clouds,cloudy(project,false));
        self.first=kinds.shared(missing);
        #[cfg(not(target_arch="wasm32"))]
        if let Some(later)=&self.later{later.first.store(self.first.bits(),std::sync::atomic::Ordering::Relaxed);}
        u32::from(self.first.bits())
    }
    /// Whether some of them are still on their way. A level that begins now
    /// would wait for them in its first frame, without a picture.
    pub fn compiling(&self,kinds:u32)->bool{
        if !self.live()||self.missing().shared(Kinds::from_bits(kinds as u8)).is_empty(){return false}
        // One that failed is left to the frame that needs it.
        #[cfg(not(target_arch="wasm32"))]
        return self.behind.is_some()||self.later.as_ref().is_none_or(|l|!l.done());
        #[cfg(target_arch="wasm32")]
        true
    }
    /// Create the kinds this frame draws with and the game opened without.
    pub(super) fn admit_kinds(&mut self,drawn:Kinds)->JsResult<()>{
        let missing=|p:&Programs|{
            let held=if p.visuals.is_none(){p.held().union(Kinds::MODELS)}else{p.held()};
            drawn.without(held)
        };
        if missing(&self.program).is_empty(){return Ok(())}
        #[cfg(not(target_arch="wasm32"))]
        if let Some(later)=self.later.take_if(|l|l.module==self.program.lighting){
            // Wait for the thread to finish them, if it can.
            while !missing(&self.program).is_empty()&&let Ok((kind,made))=later.ready.recv(){self.store(kind,made);}
            self.later=Some(later);
        }
        let wanted=missing(&self.program);
        let (d,p)=(&self.device,&self.program);
        let build=||Kind::ALL.map(|kind|wanted.has(kind).then(||kind_pipeline(d,&p.lighting,kind,p.signals.formats(),p.forward)));
        #[cfg(not(target_arch="wasm32"))]
        let made=self.compile_now(d,build)?;
        #[cfg(target_arch="wasm32")]
        let made=build();
        for (kind,made) in Kind::ALL.into_iter().zip(made){
            if let Some(made)=made{self.store(kind,Made::Surface(made));}
        }
        self.rebind_kinds();
        Ok(())
    }
    /// The same for clouds, which a change of weather can bring.
    #[cfg(not(target_arch="wasm32"))]
    pub(super) fn admit_clouds(&mut self)->JsResult<()>{
        if self.program.clouds.ready(){return Ok(())}
        let made=self.compile_now(&self.device,||CloudPipelines::new(&self.device))?;
        self.program.clouds.set(made);
        Ok(())
    }
    /// Compile what the frame cannot go on without. A backend that cannot is
    /// not opened again, and the host opens the next one: see backend.rs.
    #[cfg(not(target_arch="wasm32"))]
    fn compile_now<T>(&self,d:&Device,build:impl Fn()->T)->JsResult<T>{
        let reason=match crate::ray_query::caught(d,||crate::pipeline_batch::try_together(d,&Default::default(),build)){
            (Ok(made),None)=>return Ok(made),
            (_,Some(reason))|(Err(reason),_)=>reason,
        };
        // A device that is gone fails here too, and its backend is not to blame.
        let _=d.poll(w::PollType::Poll);
        if let Some(lost)=self.fault.lock().unwrap().as_ref().filter(|r|r.contains("device_lost")){return Err(err(lost))}
        let software=self.device_info["softwareFallback"]==true;
        Err(err(crate::backend::gave_out(d.adapter_info().backend,software,reason)))
    }
    /// Take what the thread has finished, and start it once the game runs.
    #[cfg(not(target_arch="wasm32"))]
    pub(super) fn compile_later(&mut self)->JsResult<()>{
        if self.film.is_some()||self.frames<3||self.widen_later()?{return Ok(())}
        // Rebuilt surface pipelines come from another module.
        if self.later.as_ref().is_some_and(|l|l.module!=self.program.lighting){self.later=None}
        match &self.later{
            None=>{
                let missing=self.missing();
                if !missing.is_empty(){self.later=Later::start(&self.device,&self.program,missing,self.first);}
            }
            Some(later)=>{
                let made:Vec<_>=later.ready.try_iter().collect();
                if made.is_empty(){return Ok(())}
                for (kind,made) in made{
                    if !self.program.held().has(kind){self.store(kind,made);}
                }
                self.rebind_kinds();
            }
        }
        Ok(())
    }
}

/// `compileLater` in `web/pipelines.mjs` drives these, as wgpu has no
/// asynchronous pipeline call. After the kinds, one more number stands for a
/// whole surface group.
#[cfg(target_arch="wasm32")]
const GROUP:u32=Kind::ALL.len() as u32;
#[cfg(target_arch="wasm32")]
#[wasm_bindgen]
impl Renderer{
    /// What to compile behind the game next, or nothing.
    #[wasm_bindgen(js_name=laterPipeline)]
    pub fn later_pipeline(&mut self)->Option<u32>{
        if self.outgrown().is_some(){return Some(GROUP)}
        let next=next(self.missing(),self.first).map(|kind|kind as u32);
        if next.is_some(){self.later=Some(self.program.lighting.clone());}
        next
    }
    #[wasm_bindgen(js_name=levelPipelines)]
    pub fn level_pipelines_for(&mut self,game:&Game,id:&str,manifest_text:&str)->u32{self.level_pipelines(game,id,manifest_text)}
    #[wasm_bindgen(js_name=compiling)]
    pub fn still_compiling(&self,kinds:u32)->bool{self.compiling(kinds)}
    /// Create its pipelines and drop them, for the host to collect.
    #[wasm_bindgen(js_name=createPipeline)]
    pub fn create_pipeline(&mut self,kind:u32){
        if kind==GROUP{
            self.behind=self.wider();
            if let Some(group)=&self.behind{group.compile(&self.device);}
            return
        }
        let p=&self.program;
        if let Some(&kind)=Kind::ALL.get(kind as usize){make(&self.device,&p.lighting,kind,p.signals.formats(),p.forward);}
    }
    /// Take the compiled pipelines, unless the shader changed meanwhile.
    #[wasm_bindgen(js_name=admitPipeline)]
    pub fn admit_pipeline(&mut self,kind:u32){
        if kind==GROUP{
            let Some(group)=self.behind.take().or_else(||self.wider()) else{return};
            if self.fits(&group){
                let made=group.compile(&self.device);
                self.widen(group.signals,made);
            }
            return
        }
        if self.later.as_ref()!=Some(&self.program.lighting){return}
        let Some(kind)=self.missing().iter().find(|&k|k as u32==kind) else{return};
        let p=&self.program;
        let made=make(&self.device,&p.lighting,kind,p.signals.formats(),p.forward);
        self.store(kind,made);
        self.rebind_kinds();
    }
}
