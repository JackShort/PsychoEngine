//! Pipelines that a game opens without and may still draw with. They compile
//! behind the running game, and `admit_kinds` creates one a frame needs first.
//!
//! A level can also need every surface pipeline anew, because it is the first
//! with something that their shader must know: see `Needs`. Compiling them
//! takes up to a minute in a browser, and the frame that draws with one waits
//! for it. The game therefore goes on with the `Group` it has, and takes the
//! wider one when it is done.
use super::*;
use crate::clouds::CloudPipelines;

/// Whether an environment opens with volumetric clouds, or could ever have them.
pub(super) fn cloudy(project:&world::Project,ever:bool)->bool{
    let env=&project.game.environment;
    let mut weather=world::climate::Weather::from(env);
    if ever{weather.clouds=1.;weather.cloud_density=Some(1.);}
    world::climate::ResolvedClouds::resolve(env,&weather).active
}

/// Whether lamps can light streamed ground, from the shared scene or from a cell.
pub(super) fn lit_ground(project:&world::Project,run:&world::Run)->bool{
    run.stream_world().is_some_and(|w|project.scene.entities.iter().any(|e|e.components.light.is_some())||!world::levels::stream::cell_lights(&w).is_empty())
}

/// What this game could draw with after its first frame, which it opened with
/// `opening`. A game with levels brings models this world does not have. A
/// script can lay a coat over any of them, if it knows the word: `coats`.
pub(super) fn possible(project:&world::Project,opening:Kinds,switching:bool,coats:bool)->Kinds{
    let mut kinds=Kinds::default();
    kinds.add(Kind::Coat,coats);
    // Few levels have cloth, hair or lacquer, so their pipelines wait for one: see `expect`.
    if switching{return kinds.union([Kind::Cloth,Kind::Hair,Kind::Coat].into_iter().fold(Kinds::ALL,|all,kind|all.without(Kinds::one(kind))))}
    // Any model can fade.
    kinds.add(Kind::Sheer,true);
    kinds.add(Kind::Blend,coats||Kind::OPAQUE.iter().any(|&(program,kind)|opening.has(kind)&&Kind::blended(program)==Kind::Blend));
    kinds.add(Kind::ViewmodelBlend,true);
    kinds.add(Kind::Clouds,cloudy(project,true));
    // Once there is a lamp, which an edit can add: see `missing`.
    kinds.add(Kind::LitGround,true);
    kinds
}

/// The kind to compile next: one that a level waits for, if there is one.
fn next(left:Kinds,first:Kinds)->Option<Kind>{left.shared(first).iter().next().or(left.iter().next())}

enum Made{Surface(RenderPipeline),Clouds(CloudPipelines),LitGround(far_field::Pipelines),Cloth(Option<Arc<dyn crate::gpu_sim::SimPrograms>>)}
fn make(d:&Device,module:&w::ShaderModule,kind:Kind,signals:&opaque::Demand,forward:ForwardFeatures)->Made{
    if kind==Kind::LitGround{return Made::LitGround(far_field::Pipelines::new(d,signals.formats(),true))}
    if kind==Kind::Clouds{return Made::Clouds(CloudPipelines::new(d))}
    if kind==Kind::Cloth{return Made::Cloth(crate::gpu_sim::PresentationSim::compile(d))}
    Made::Surface(kind_pipeline(d,module,kind,signals,forward))
}

/// One thread that compiles the kinds left over, one after another.
#[cfg(not(target_arch="wasm32"))]
pub(super) struct Later{
    module:w::ShaderModule,
    ready:std::sync::mpsc::Receiver<(Kind,Made)>,
    stop:Arc<std::sync::atomic::AtomicBool>,
    /// The kinds that the next level opens with.
    first:Arc<std::sync::atomic::AtomicU16>,
    /// What it was asked for, with the kinds of the threads before it.
    asked:Kinds,
    thread:Option<std::thread::JoinHandle<()>>,
}
#[cfg(not(target_arch="wasm32"))]
impl Later{
    pub(super) fn start(d:&Device,p:&Programs,kinds:Kinds,first:Kinds)->Option<Self>{
        let (send,ready)=std::sync::mpsc::channel();
        let stop=Arc::new(std::sync::atomic::AtomicBool::new(false));
        let first=Arc::new(std::sync::atomic::AtomicU16::new(first.bits()));
        let (d,module,forward,signals,halt,ahead)=(d.clone(),p.lighting.clone(),p.forward,p.signals,stop.clone(),first.clone());
        // Shader translation recurses deeply in unoptimized builds.
        let thread=std::thread::Builder::new().name("later pipelines".into()).stack_size(16<<20).spawn(move||{
            let mut left=kinds;
            while let Some(kind)=next(left,Kinds::from_bits(ahead.load(std::sync::atomic::Ordering::Relaxed))){
                left=left.without(Kinds::one(kind));
                if halt.load(std::sync::atomic::Ordering::Relaxed){return}
                // One that fails is created again by the frame that needs it.
                if let (made,None)=crate::ray_query::caught(&d,||make(&d,&module,kind,&signals,forward))
                    &&send.send((kind,made)).is_err(){return}
            }
        }).ok()?;
        Some(Self{module:p.lighting.clone(),ready,stop,first,asked:kinds,thread:Some(thread)})
    }
    fn done(&self)->bool{self.thread.as_ref().is_none_or(|t|t.is_finished())}
    /// A driver that is inside one pipeline for as long as `work` takes.
    #[cfg(test)]
    pub(super) fn slow(p:&Programs,work:impl FnOnce()+Send+'static)->Self{
        let (_,ready)=std::sync::mpsc::channel();
        Self{module:p.lighting.clone(),ready,stop:Default::default(),first:Default::default(),asked:Kinds::ALL,thread:Some(std::thread::spawn(work))}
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

/// What worlds bring that the shader of the surface pipelines leaves out
/// until one of them does.
#[derive(Clone,Copy,Default,PartialEq,Eq)]
pub(super) struct Needs{
    /// Materials that stream tiles, and those with 1K and 2K maps. Without
    /// these the 512 array stands in.
    tiles:bool,detail:bool,
    /// Cameras that draw into a texture, and simulated cloth and
    /// hair. Without these a picture is wrong.
    rtt:bool,sim:bool,
    /// Light from a bake. Without it the live probes light the level.
    baked:bool,
    /// Lamps, and those with a shape. Without these a lamp stays dark, or
    /// lights like a point. Levels bring programs that hold both.
    lamps:bool,shapes:bool,
}
impl Needs{
    fn or(self,o:Self)->Self{Self{tiles:self.tiles||o.tiles,detail:self.detail||o.detail,rtt:self.rtt||o.rtt,sim:self.sim||o.sim,baked:self.baked||o.baked,
        lamps:self.lamps||o.lamps,shapes:self.shapes||o.shapes}}
    fn without(self,o:Self)->Self{Self{tiles:self.tiles&&!o.tiles,detail:self.detail&&!o.detail,rtt:self.rtt&&!o.rtt,sim:self.sim&&!o.sim,baked:self.baked&&!o.baked,
        lamps:self.lamps&&!o.lamps,shapes:self.shapes&&!o.shapes}}
    fn any(self)->bool{self!=Self::default()}
    /// Those that no picture can do without.
    fn firm(self)->Self{Self{tiles:false,detail:false,baked:false,lamps:false,shapes:false,..self}}
    /// What a level that is on its way will need.
    fn of(manifest:&Manifest,project:&world::Project,compact:bool)->Self{
        let any=|f:fn(&art::material::Layer)->bool|!compact&&manifest.materials.iter().any(f);
        Self{tiles:any(|m|m.virtual_edge.is_some()),detail:any(|m|m.detail_edge.is_some()),rtt:rtt::has_render_targets(project),
            sim:crate::gpu_sim::PresentationSim::has_eligible_models(&manifest.visuals,project),baked:crate::baked::holds(&manifest.visuals),lamps:false,shapes:false}
    }
    /// What these lamps need.
    fn of_lamps(lamps:&[Radiance])->Self{
        Self{lamps:!lamps.is_empty(),shapes:lamps.iter().any(|l|l.shape_kind()!=0),..Self::default()}
    }
}
/// How a surface group is specialized for them.
#[derive(Clone,Copy,PartialEq,Eq)]
pub(super) struct Shape{signals:opaque::Demand,detail:bool,rtt:bool,forward:ForwardFeatures}

/// After the kinds, one more number stands for a whole surface group.
const GROUP:u32=Kind::ALL.len() as u32;
/// Everything a wider surface group is compiled from.
pub(super) struct Group{
    shape:Shape,
    /// The module in use when this group began. Another one means that the
    /// surface pipelines were rebuilt meanwhile, and this group is out of date.
    from:w::ShaderModule,
    models:bool,graph:Option<world::graphics::Graph>,
    kinds:Kinds,resolve:bool,
    masters:Option<custom_pipelines::PreparedReconcile>,
    /// Another place for the notes of glossy surfaces, if the shape has one.
    keep:Option<crate::glossy::Keep>,
}
type Compiled=(SurfacePrograms,Option<custom_pipelines::CompileBatchOutput>,Option<crate::glossy::Programs>);
impl Group{
    fn compile(&self,d:&Device)->Compiled{
        (SurfacePrograms::new(d,self.models,self.graph.as_ref(),self.shape.signals,self.shape.forward,self.shape.detail,self.shape.rtt,self.kinds,self.resolve),
            self.masters.as_ref().map(|m|m.compile(d)),self.keep.map(|keep|crate::glossy::Programs::new(d,keep)))
    }
}

/// A group that a thread compiles.
#[cfg(not(target_arch="wasm32"))]
pub(super) struct Behind{group:Arc<Group>,stop:Arc<std::sync::atomic::AtomicBool>,thread:Option<std::thread::JoinHandle<Option<Compiled>>>}
#[cfg(not(target_arch="wasm32"))]
impl Behind{
    fn start(d:&Device,group:Group,awaited:bool)->Option<Self>{
        let (group,stop)=(Arc::new(group),Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let (d,own,halt)=(d.clone(),group.clone(),stop.clone());
        // Shader translation recurses deeply in unoptimized builds.
        let thread=std::thread::Builder::new().name("surface pipelines".into()).stack_size(16<<20).spawn(move||{
            if awaited{crate::pipeline_batch::awaited()}
            let (made,failure)=crate::ray_query::caught(&d,||crate::pipeline_batch::together_behind(&d,&halt,awaited,||own.compile(&d)));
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
        let rest=[s.normals.is_some(),s.ids.is_some(),s.material_ids.is_some(),s.scatter.is_some(),s.glossy.is_some(),s.indirect.is_some()]
            ==[signals.normals,signals.ids,signals.material_ids,signals.scatter,signals.notes_apart(),signals.indirect];
        if rest&&signals.feedback&&s.feedback.is_none(){
            self.signals.feedback=opaque::Demand{feedback:true,..Default::default()}.allocate(d,self.color.width,self.color.height).feedback;
        }
        rest
    }
}

impl Renderer{
    /// Whether a picture may show materials coarser than they are for a
    /// moment. Films, captures and previews wait for the pipelines instead.
    pub(super) fn live(&self)->bool{self.film.is_none()&&!self.exact}
    /// Take what this renderer would wait for when it is dropped, and call it off.
    #[cfg(not(target_arch="wasm32"))]
    pub fn leave(&mut self)->Leftover{
        let (later,behind)=(self.later.take(),self.behind.take());
        if let Some(later)=&later{later.stop.store(true,std::sync::atomic::Ordering::Relaxed);}
        if let Some(behind)=&behind{behind.stop();}
        Leftover{_later:later,_behind:behind,_device:self.device.clone()}
    }
    /// What the surface group knows.
    fn known(&self)->Needs{
        let p=&self.program;
        let (lamps,shapes)=p.forward.lamps();
        Needs{tiles:p.signals.feedback,detail:p.detail,rtt:p.rtt,sim:p.signals.presentation_sim,baked:p.signals.baked,lamps,shapes}
    }
    /// What this world has and the surface group lacks.
    fn lacking(&self)->Needs{
        let r=&self.steady;
        Needs{tiles:!self.compact&&r.materials.tiles.active(),detail:!self.compact&&r.materials.has_detail(),rtt:r.rtt.has_targets(),
            sim:r.world.visuals.as_ref().is_some_and(|v|v.uses_presentation_sim()),
            baked:r.world.visuals.as_ref().and_then(|v|v.baked.as_ref()).is_some_and(|b|b.light.layers>0),
            ..Needs::of_lamps(r.lamps.current())}.without(self.known())
    }
    /// The surface group for this world and the next level, if this one is not
    /// enough. None when the attachments have no room for what is missing.
    pub(super) fn outgrown(&self)->Option<Shape>{
        let more=self.lacking().or(self.ahead.without(self.known()));
        if !more.any(){return None}
        let p=&self.program;
        let mut signals=p.signals.with_glossy(false).with_indirect(false).with_feedback(p.signals.feedback||more.tiles).with_indirect(!self.compact).with_glossy(p.signals.glossy);
        signals.presentation_sim|=more.sim;
        signals.baked|=more.baked;
        let next=Shape{signals,detail:p.detail||more.detail,rtt:p.rtt||more.rtt,forward:p.forward.with_lamps(more.lamps,more.shapes)};
        (next!=Shape{signals:p.signals,detail:p.detail,rtt:p.rtt,forward:p.forward}).then_some(next)
    }
    fn wider(&self)->Option<Group>{
        let shape=self.outgrown()?;
        let p=&self.program;
        let graph=p.graph.spec.clone();
        let env=custom_pipelines::ForwardEnvKey::new(shape.signals,shape.forward,shape.detail,shape.rtt,p.surface.ray_queries,graphics::graph_materials_digest(graph.as_ref())).with_notes(p.sorter.is_some());
        Some(Group{shape,from:p.lighting.clone(),models:p.visuals.is_some(),
            kinds:p.held().union(self.first.shared(self.missing())),resolve:p.custom.deferred_opaque_masters()>0||p.surface.custom_resolve_ready(),
            keep:shape.signals.keep().filter(|&k|p.glossy.as_ref().is_none_or(|g|g.keep!=k)),
            masters:p.custom.ahead(graph.as_ref(),env),graph})
    }
    /// Whether nothing else has changed or added surface pipelines since.
    fn fits(&self,group:&Group)->bool{
        let p=&self.program;
        group.from==p.lighting&&self.outgrown()==Some(group.shape)&&p.held().without(group.kinds).is_empty()
            &&(group.resolve||!p.surface.custom_resolve_ready())
    }
    /// Draw with the wider group from the next frame on.
    fn widen(&mut self,Shape{signals,rtt,forward,..}:Shape,(surface,masters,glossy):Compiled){
        if rtt{self.steady.rtt.allocate(&self.device,&self.program,self.compact);}
        let p=&mut self.program;
        p.signals=signals;
        p.forward=forward;
        p.surface=surface;
        if glossy.is_some()||signals.keep().is_none(){p.glossy=glossy;}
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
    /// Before a frame: compile what its picture cannot do without, and wait.
    pub(super) fn admit_needs(&mut self)->JsResult<()>{
        let lacking=if self.live(){self.lacking().firm()}else{self.lacking().or(self.ahead.without(self.known()))};
        if lacking.any(){self.widen_now()?;}
        self.steady.materials.show_detail(&self.queue,self.program.detail);
        Ok(())
    }
    /// Lamps that a still or a film brings for this picture alone, or that a
    /// script gave another shape. A running game sees them a frame later.
    pub(super) fn foresee_lamps(&mut self,game:&Game,own:Option<&[Radiance]>,cues:bool){
        if self.live()||self.program.forward.lamps()==(true,true){return}
        let mut needs=Needs::of_lamps(own.unwrap_or_default());
        needs.lamps|=cues;
        let poses=game.run.state.play.iter().flat_map(|p|p.poses.values());
        needs.shapes|=poses.filter_map(|p|p.light.as_ref()).any(|l|l.source.is_some());
        self.ahead=self.ahead.or(needs);
    }
    fn widen_now(&mut self)->JsResult<()>{
        let Some(group)=self.wider() else{return Ok(())};
        #[cfg(not(target_arch="wasm32"))]
        let made=self.compile_now(&self.device,||group.compile(&self.device))?;
        #[cfg(target_arch="wasm32")]
        let made=group.compile(&self.device);
        self.widen(group.shape,made);
        Ok(())
    }
    /// The same behind the game. True while there is a group to wait for.
    #[cfg(not(target_arch="wasm32"))]
    fn widen_later(&mut self,awaited:bool)->JsResult<bool>{
        if let Some(behind)=&self.behind{
            if !self.fits(&behind.group){behind.stop()}
            // The other thread holds the module that this group replaces.
            if !behind.done()||self.later.as_ref().is_some_and(|l|!l.done()){return Ok(true)}
            self.later=None;
            let (group,made)=self.behind.take().unwrap().take();
            if self.fits(&group){
                match made{
                    Some(made)=>self.widen(group.shape,made),
                    // Once more, for the error and the next backend.
                    None=>self.widen_now()?,
                }
            }
        }
        if self.kinds_first(){return Ok(false)}
        let Some(group)=self.wider() else{return Ok(false)};
        if let Some(later)=&self.later{later.stop.store(true,std::sync::atomic::Ordering::Relaxed);}
        self.behind=Behind::start(&self.device,group,awaited);
        if self.behind.is_none(){self.widen_now()?}
        Ok(self.behind.is_some())
    }
    /// Whether the next level waits for kinds alone. They come before the
    /// group then, as it takes longer.
    fn kinds_first(&self)->bool{
        !self.ahead.without(self.known()).firm().any()&&self.compiling(u32::from(self.first.bits()))
    }
    /// The pipelines of cloth and hair, from an earlier level or this one.
    pub(super) fn sim_programs(&self)->Option<Arc<dyn crate::gpu_sim::SimPrograms>>{
        self.program.sims.clone().or_else(||self.steady.world.visuals.as_ref()?.sim_programs())
    }
    /// Kinds this game may need and has not compiled.
    fn missing(&self)->Kinds{
        let p=&self.program;
        let mut held=p.held();
        held.add(Kind::Clouds,p.clouds.ready());
        held.add(Kind::LitGround,!self.cells.lamps()||p.lit_ground.as_ref().is_some_and(|g|g.fit(p.signals.formats())));
        held.add(Kind::Cloth,self.sim_programs().is_some());
        held.add(Kind::ViewmodelBlend,!self.switching&&!self.steady.world.visuals.as_ref().is_some_and(|v|v.has_any_viewmodel()));
        if p.visuals.is_none(){held=held.union(Kinds::MODELS)}
        self.possible.without(held)
    }
    fn store(&mut self,kind:Kind,made:Made){
        match made{
            Made::Surface(pipeline)=>self.program.surface.kinds[kind as usize]=Some(pipeline),
            Made::Clouds(clouds)=>self.program.clouds.set(clouds),
            Made::LitGround(ground)=>self.program.lit_ground=Some(ground),
            Made::Cloth(sims)=>self.program.sims=sims,
        }
    }
    pub(super) fn rebind_kinds(&mut self){
        self.bind=SteadyBindings::new(&self.device,&self.program,&self.steady,self.water_records_buffer());
        self.targets.rebind_steady(&self.device,&self.program,&self.steady,self.bind.viewmodel_uniform());
        self.rebind_subs();
        self.invalidate_live_inspector();
    }
    /// Wait for what comes later on a busy computer: what a frame reads back, such as the
    /// brightness, and the programs that compile behind the game. Else two pictures of the same
    /// scene differ.
    #[cfg(test)]
    pub(crate) fn catch_up(&self){
        self.device.poll(w::PollType::wait_indefinitely()).unwrap();
        while self.later.as_ref().is_some_and(|l|!l.done()){
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    /// What a level opens with and this game has yet to compile. The game asks
    /// once a level is on its way, so these go before the others.
    pub fn level_pipelines(&mut self,game:&Game,id:&str,manifest_text:&str)->u32{
        if !self.live(){return 0}
        // A level that does not fit fails where it is prepared.
        let Ok(manifest)=world::parse_json::<Manifest>(manifest_text) else{return 0};
        let own;
        let project=if game.project.scene.scene==id{&game.project}else{
            let Ok(project)=game.run.level_presentation(id) else{return 0};
            own=project;&own
        };
        self.expect(&manifest,project,lit_ground(project,&game.run))
    }
    pub(super) fn expect(&mut self,manifest:&Manifest,project:&world::Project,lamps:bool)->u32{
        let mut kinds=crate::surfaces::opening(manifest,project);
        kinds.add(Kind::Clouds,cloudy(project,false));
        kinds.add(Kind::LitGround,lamps);
        self.ahead=Needs::of(manifest,project,self.compact);
        kinds.add(Kind::Cloth,self.ahead.sim);
        self.possible.add(Kind::Cloth,self.ahead.sim);
        self.possible.add(Kind::Hair,kinds.has(Kind::Hair));
        self.possible.add(Kind::Coat,kinds.has(Kind::Coat));
        self.first=kinds.shared(self.missing());
        #[cfg(not(target_arch="wasm32"))]
        if let Some(later)=&self.later{later.first.store(self.first.bits(),std::sync::atomic::Ordering::Relaxed);}
        let group=if self.ahead.without(self.known()).firm().any(){1<<GROUP}else{0};
        u32::from(self.first.bits())|group
    }
    /// The level is here, or will not come.
    pub(super) fn arrived(&mut self){
        self.first=Kinds::default();
        self.ahead=Needs::default();
    }
    /// Whether some of them are still on their way. A level that begins now
    /// would wait for them in its first frame, without a picture.
    pub fn compiling(&self,what:u32)->bool{
        if !self.live(){return false}
        if what>>GROUP&1!=0&&self.ahead.without(self.known()).firm().any(){return true}
        let waits=self.missing().shared(Kinds::from_bits(what as u16));
        if waits.is_empty(){return false}
        // One that failed is left to the frame that needs it. A thread for
        // another module is followed by one for this, and so is one that was
        // not asked for all of them.
        #[cfg(not(target_arch="wasm32"))]
        return self.behind.is_some()||self.later.as_ref().is_none_or(|l|!l.done()||l.module!=self.program.lighting||!waits.without(l.asked).is_empty());
        #[cfg(target_arch="wasm32")]
        true
    }
    /// Create the kinds this frame draws with and the game opened without.
    pub(super) fn admit_kinds(&mut self,drawn:Kinds)->JsResult<()>{
        let missing=|p:&Programs|{
            let mut held=if p.visuals.is_none(){p.held().union(Kinds::MODELS)}else{p.held()};
            // It draws the same picture, only slower.
            held.add(Kind::Sheer,held.has(Kind::Blend));
            drawn.without(held)
        };
        if missing(&self.program).is_empty(){return Ok(())}
        #[cfg(not(target_arch="wasm32"))]
        if let Some(later)=self.later.take_if(|l|l.module==self.program.lighting){
            // Wait for the thread to finish them, if it can, before all it has left.
            later.first.store(missing(&self.program).bits(),std::sync::atomic::Ordering::Relaxed);
            while !missing(&self.program).is_empty()&&let Ok((kind,made))=later.ready.recv(){self.store(kind,made);}
            later.first.store(self.first.bits(),std::sync::atomic::Ordering::Relaxed);
            self.later=Some(later);
        }
        let wanted=missing(&self.program);
        let (d,p)=(&self.device,&self.program);
        let build=||Kind::ALL.map(|kind|wanted.has(kind).then(||kind_pipeline(d,&p.lighting,kind,&p.signals,p.forward)));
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
    /// The same for lamps on streamed ground. A running game draws it unlit
    /// until they are ready.
    pub(super) fn admit_ground(&mut self)->JsResult<()>{
        if self.live()||!self.missing().has(Kind::LitGround){return Ok(())}
        let formats=self.program.signals.formats();
        #[cfg(not(target_arch="wasm32"))]
        let made=self.compile_now(&self.device,||far_field::Pipelines::new(&self.device,formats,true))?;
        #[cfg(target_arch="wasm32")]
        let made=far_field::Pipelines::new(&self.device,formats,true);
        self.program.lit_ground=Some(made);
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
    /// `awaited` says that the game stands still until it can ask for tiles.
    #[cfg(not(target_arch="wasm32"))]
    pub(super) fn compile_later(&mut self,awaited:bool)->JsResult<()>{
        if self.film.is_some()||self.frames<3||self.widen_later(awaited)?{return Ok(())}
        // Rebuilt surface pipelines come from another module. The thread for
        // the old one ends with the pipeline it is in, and frames go on until then.
        if let Some(old)=self.later.as_ref().filter(|l|l.module!=self.program.lighting){
            old.stop.store(true,std::sync::atomic::Ordering::Relaxed);
            if !old.done(){return Ok(())}
            self.later=None;
        }
        match &self.later{
            None=>{
                let missing=self.missing();
                if !missing.is_empty(){self.later=Later::start(&self.device,&self.program,missing,self.first);}
            }
            Some(later)=>{
                let made:Vec<_>=later.ready.try_iter().collect();
                if made.is_empty(){
                    // Something new, such as the first lamp over streamed ground.
                    let (asked,more)=(later.asked,self.missing().without(later.asked));
                    if later.done()&&!more.is_empty(){
                        self.later=Later::start(&self.device,&self.program,more,self.first);
                        if let Some(later)=&mut self.later{later.asked=asked.union(more);}
                    }
                    return Ok(())
                }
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
/// asynchronous pipeline call.
#[cfg(target_arch="wasm32")]
#[wasm_bindgen]
impl Renderer{
    /// What to compile behind the game next, or nothing.
    #[wasm_bindgen(js_name=laterPipeline)]
    pub fn later_pipeline(&mut self)->Option<u32>{
        if !self.kinds_first()&&self.outgrown().is_some(){return Some(GROUP)}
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
        if let Some(&kind)=Kind::ALL.get(kind as usize){make(&self.device,&p.lighting,kind,&p.signals,p.forward);}
    }
    /// Take the compiled pipelines, unless the shader changed meanwhile.
    #[wasm_bindgen(js_name=admitPipeline)]
    pub fn admit_pipeline(&mut self,kind:u32){
        if kind==GROUP{
            let Some(group)=self.behind.take().or_else(||self.wider()) else{return};
            if self.fits(&group){
                let made=group.compile(&self.device);
                self.widen(group.shape,made);
            }
            return
        }
        if self.later.as_ref()!=Some(&self.program.lighting){return}
        let Some(kind)=self.missing().iter().find(|&k|k as u32==kind) else{return};
        let p=&self.program;
        let made=make(&self.device,&p.lighting,kind,&p.signals,p.forward);
        self.store(kind,made);
        self.rebind_kinds();
    }
}
