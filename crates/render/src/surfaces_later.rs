//! Pipelines that a game opens without and may still draw with. They compile
//! behind the running game, and `admit_kinds` creates one a frame needs first.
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

enum Made{Surface(RenderPipeline),Clouds(CloudPipelines)}
fn make(d:&Device,module:&w::ShaderModule,kind:Kind,formats:&[TextureFormat],forward:ForwardFeatures)->Made{
    if kind==Kind::Clouds{return Made::Clouds(CloudPipelines::new(d))}
    Made::Surface(kind_pipeline(d,module,kind,formats,forward))
}

/// One thread that compiles the kinds left over, in order.
#[cfg(not(target_arch="wasm32"))]
pub(super) struct Later{
    module:w::ShaderModule,
    ready:std::sync::mpsc::Receiver<(Kind,Made)>,
    stop:Arc<std::sync::atomic::AtomicBool>,
    thread:Option<std::thread::JoinHandle<()>>,
}
#[cfg(not(target_arch="wasm32"))]
impl Later{
    fn start(d:&Device,p:&Programs,kinds:Kinds)->Option<Self>{
        let (send,ready)=std::sync::mpsc::channel();
        let stop=Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (d,module,forward,formats,halt)=(d.clone(),p.lighting.clone(),p.forward,p.signals.formats().to_vec(),stop.clone());
        // Shader translation recurses deeply in unoptimized builds.
        let thread=std::thread::Builder::new().name("later pipelines".into()).stack_size(16<<20).spawn(move||{
            for kind in kinds.iter(){
                if halt.load(std::sync::atomic::Ordering::Relaxed){return}
                // One that fails is created again by the frame that needs it.
                if let (made,None)=crate::ray_query::caught(&d,||make(&d,&module,kind,&formats,forward))
                    &&send.send((kind,made)).is_err(){return}
            }
        }).ok()?;
        Some(Self{module:p.lighting.clone(),ready,stop,thread:Some(thread)})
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

impl Renderer{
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
    fn rebind_kinds(&mut self){
        self.bind=SteadyBindings::new(&self.device,&self.program,&self.steady,self.water_records_buffer());
        self.targets.rebind_steady(&self.device,&self.program,&self.steady,self.bind.viewmodel_uniform());
        self.rebind_subs();
        self.invalidate_live_inspector();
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
    pub(super) fn compile_later(&mut self){
        if self.film.is_some()||self.frames<3{return}
        // Rebuilt surface pipelines come from another module.
        if self.later.as_ref().is_some_and(|l|l.module!=self.program.lighting){self.later=None}
        match &self.later{
            None=>{
                let missing=self.missing();
                if !missing.is_empty(){self.later=Later::start(&self.device,&self.program,missing);}
            }
            Some(later)=>{
                let made:Vec<_>=later.ready.try_iter().collect();
                if made.is_empty(){return}
                for (kind,made) in made{
                    if !self.program.held().has(kind){self.store(kind,made);}
                }
                self.rebind_kinds();
            }
        }
    }
}

/// `compileLater` in `web/pipelines.mjs` drives these, as wgpu has no
/// asynchronous pipeline call.
#[cfg(target_arch="wasm32")]
#[wasm_bindgen]
impl Renderer{
    /// The next pipeline to compile behind the game, or nothing.
    #[wasm_bindgen(js_name=laterPipeline)]
    pub fn later_pipeline(&mut self)->Option<u32>{
        self.later=Some(self.program.lighting.clone());
        self.missing().iter().next().map(|kind|kind as u32)
    }
    /// Create its pipelines and drop them, for the host to collect.
    #[wasm_bindgen(js_name=createPipeline)]
    pub fn create_pipeline(&self,kind:u32){
        let p=&self.program;
        if let Some(&kind)=Kind::ALL.get(kind as usize){make(&self.device,&p.lighting,kind,p.signals.formats(),p.forward);}
    }
    /// Take the compiled pipelines, unless the shader changed meanwhile.
    #[wasm_bindgen(js_name=admitPipeline)]
    pub fn admit_pipeline(&mut self,kind:u32){
        if self.later.as_ref()!=Some(&self.program.lighting){return}
        let Some(kind)=self.missing().iter().find(|&k|k as u32==kind) else{return};
        let p=&self.program;
        let made=make(&self.device,&p.lighting,kind,p.signals.formats(),p.forward);
        self.store(kind,made);
        self.rebind_kinds();
    }
}
