// The renderer and most of its helpers compile for wasm32 only, so a native
// or test build leaves them unused. Dead code is still reported for wasm32.
#![cfg_attr(not(target_arch="wasm32"),allow(dead_code))]
//! WebAssembly boundary. DOM input and audio live on the page. This instance runs in a worker.
//! The desktop player links the same crate natively. See docs/native-player.md.
mod materials;
mod prepare;
// Stock and generated web players both import render directly.
mod gpu_policy;
pub use gpu_policy::GpuPolicy;
#[cfg(target_arch="wasm32")]mod memory;
/// Headless GPU baker for programmable `MaterialAsset` and `MaterialInstance` assets.
pub mod material_bake;
mod audio;
#[cfg(not(target_arch="wasm32"))]
pub mod bundle;
pub mod playback;
#[doc(hidden)]
pub mod dome;
/// Volumetric cloud render-host contract and dormant 1x1 stand-in.
pub mod clouds;
/// Secondary Wasm instance on the streaming worker. No GPU resource ownership.
/// `format` is the renderer's block format (`Renderer.virtualFormat`), so
/// that the presenting thread only copies the blocks. `edge` leaves out finer
/// levels.
#[wasm_bindgen]
pub fn prepare_tile(data:&[u8],format:u32,edge:Option<u32>)->JsResult<Vec<u8>>{
    let format=art::material::tiled::format_from(format).map_err(err)?;
    // A quarter of the processor per map leaves the rest to the game while two
    // large maps load. A browser worker has one thread.
    #[cfg(not(target_arch="wasm32"))]
    let threads=std::thread::available_parallelism().map_or(1,|n|(n.get()/4).clamp(1,8));
    #[cfg(target_arch="wasm32")]
    let threads=1;
    art::material::prepare_on(data,format,edge,threads).map_err(err)
}
/// Decode the tiles of a virtual page named in `mask` and encode them in
/// the renderer's block format (`Renderer.virtualFormat`). Worker side.
#[wasm_bindgen]
pub fn prepare_virtual_page(data:&[u8],mask:u32,format:u32)->JsResult<Vec<u8>>{
    let format=art::material::tiled::format_from(format).map_err(err)?;
    art::material::tiled::prepare(data,mask,format).map_err(err)
}
/// The block encoder the renderer runs at upload, for load-time measurement
/// and decoder cross-checks. `format` is `bc7`, `astc` or `etc2`.
#[wasm_bindgen]
pub fn encode_blocks(format:&str,rgba:&[u8],width:u32,height:u32)->JsResult<Vec<u8>>{
    use art::material::block::Format;
    let format=match format{"bc7"=>Format::Bc7,"astc"=>Format::Astc4x4,"etc2"=>Format::Etc2Rgba8,_=>return Err(err("expected bc7, astc or etc2"))};
    if width==0||height==0||rgba.len()as u64!=4*u64::from(width)*u64::from(height){return Err(err("expected width*height RGBA8 texels"))}
    Ok(format.encode(rgba,width,height).unwrap())
}
#[wasm_bindgen]
pub fn prepare_background(data:&[u8])->JsResult<Vec<u8>>{art::backdrop::decode(data).map_err(err)}
/// Input rules shared with the desktop player.
pub mod input;
/// Native compiled render plugin contracts and registry.
pub mod plugin;
pub use plugin::link_shader;
mod instances;
mod refinement;
#[doc(hidden)]
pub mod temporal;
mod baked;
mod behind;
mod bloom;
mod visbuffer;
pub(crate) mod custom_gbuf;
#[cfg(not(target_arch="wasm32"))]
pub(crate) mod notes;
mod residency;
#[doc(hidden)]
pub mod visual;
mod surfaces;
mod stream;
#[cfg(not(target_arch="wasm32"))]
pub use stream::{PageReader,ReadyPage};
mod levels;
mod camera_arm;
mod presentation_preview;
#[doc(hidden)]
pub mod tier;
mod pools;
#[cfg(not(target_arch="wasm32"))]mod card;
#[cfg(windows)]mod loss;
#[cfg(not(target_arch="wasm32"))]pub mod broken_off;
mod output;
mod notices;
mod render;
pub use render::StreamArchive;
#[cfg(not(target_arch="wasm32"))]mod loading;
#[cfg(not(target_arch="wasm32"))]pub use loading::{Brand,Loading};
mod ui;
/// GPU particle emitter & stateful simulation render-host contract.
pub mod particles;
/// Presentation-only XPBD cloth & hair-strand groom simulation host contract.
pub mod gpu_sim;
mod reel;
pub mod post;
#[doc(hidden)]
pub mod timing;
pub mod gpu_parts;
mod marks;
#[doc(hidden)]
pub mod shared;
pub use render::diagnostics::{DiagnosticOutput, ReferenceOutput};
#[cfg(not(target_arch="wasm32"))]
pub use {render::{Renderer,PreparedLevel,planar::{Flat,PlanarRenderer},native::{Canvas,Connecting,Handoff,Image8,Leftover,Level,Opening,Prepared,Screen,BESIDE}},output::highlights,camera_arm::CameraController,audio::{SoundBank,SoundProbe},shared::Packet};
/// Milliseconds since first use, like `performance.now()` on the page. It
/// labels presentation and profiling samples and never reaches the simulation.
/// The desktop player calls it first thing, so its launch stages start there.
#[cfg(not(target_arch="wasm32"))]
pub fn timestamp()->f64{
    static ORIGIN:std::sync::OnceLock<std::time::Instant>=std::sync::OnceLock::new();
    ORIGIN.get_or_init(std::time::Instant::now).elapsed().as_secs_f64()*1000.
}
#[doc(hidden)]
pub mod gpu;
#[doc(hidden)]
pub mod lighting;
mod saves;
pub use saves::{SaveReplay,open_run};
mod traced;
#[cfg(not(target_arch="wasm32"))]mod ray_query;
#[cfg(not(target_arch="wasm32"))]
#[doc(hidden)]
pub mod pipeline_batch;
#[cfg(not(target_arch="wasm32"))]mod backend;
#[cfg(not(target_arch="wasm32"))]pub mod journal;
#[cfg(not(target_arch="wasm32"))]pub use backend::{ComputeDevice, GAVE_OUT, compute_device};
#[cfg(windows)]mod dxil_cache;
mod debug_draw;
#[doc(hidden)]
pub mod lamps;
mod light_profiles;
mod sun_pair;
mod shadow_attribution;
mod shadow_cache;
mod sun_tiles;
/// Player- and live-mode-configurable graphics scalability settings.
pub mod scalability;
pub mod cadence;
mod frame_clock;
mod frame_feedback;
pub use frame_feedback::FrameFeedback;
mod level_policy;
pub use level_policy::prefetch_quote;
pub mod save_book;
pub mod progress_book;
mod web_journal;
mod network_client;
pub mod stream_policy;
pub mod stream_book;
pub mod pacing;
mod quality;mod cascades;mod decals;
#[doc(hidden)]
pub mod bends;
mod skin;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod test_card;
#[cfg(test)]
mod finish_tests;
#[cfg(test)]
mod glass_tests;
#[cfg(test)]
mod lamp_shadow_tests;
mod glossy;
mod haze_shadow;
mod nearby;
mod shadows;
#[doc(hidden)]
pub mod rig;
#[cfg_attr(not(target_arch="wasm32"),allow(dead_code))]
#[doc(hidden)]
pub mod lens;
#[cfg_attr(not(target_arch="wasm32"),allow(dead_code))]mod stereo;
use wasm_bindgen::prelude::*;
use world::{Command,Project,Run,Recording,PLAYER_NONE};
use serde_json::{json,Value};

#[cfg(target_arch="wasm32")]
#[wasm_bindgen]
extern "C"{
    #[wasm_bindgen(js_namespace = performance,js_name = now)]
    fn timestamp()->f64;
}
// A JsValue cannot exist outside a JavaScript host. Natively every fallible
// boundary call reports the same text as a plain string.
#[cfg(target_arch="wasm32")]
pub(crate) type Fault=JsValue;
#[cfg(not(target_arch="wasm32"))]
pub type Fault=String;
#[cfg(target_arch="wasm32")]
fn err(e:impl std::fmt::Display)->Fault{JsValue::from_str(&e.to_string())}
#[cfg(not(target_arch="wasm32"))]
fn err(e:impl std::fmt::Display)->Fault{e.to_string()}
type JsResult<T>=std::result::Result<T,Fault>;
#[cfg(all(target_arch="wasm32",feature="portable-ui"))]
fn fault_text(e:&Fault)->Option<String>{e.as_string()}
#[cfg(all(not(target_arch="wasm32"),feature="portable-ui"))]
fn fault_text(e:&Fault)->Option<String>{Some(e.clone())}
// A restore can replace simulation state even at an unchanged tick.
fn scene_epoch()->u32{
    std::thread_local!{static NEXT:std::cell::Cell<u32>=const{std::cell::Cell::new(0)}}
    NEXT.with(|v|{let id=v.get().wrapping_add(1);v.set(id);id})
}
#[cfg(all(target_arch = "wasm32", target_feature = "atomics"))]
mod web_ticks;

#[wasm_bindgen]
pub struct Game{
    renderer_epoch:u32,
    base_revision:String,
    project:Project,run:Run,metrics:Vec<f32>,monitoring:bool,spans:Vec<f64>,
    shell_source:std::sync::Weak<world::levels::stream::World>,
    preview_params:std::collections::BTreeMap<String,world::ParamValue>,
    sequence:Option<world::sequence::SequencePlayer>,
    /// What the last change of the scene moved or painted, if that was all it did.
    pub(crate) rearranged:Option<world::rearranged::Rearranged>,
    capture_captions:Option<Box<playback::captions::Captions>>,
}
impl Game{
    /// Begin the next ticks beside this thread. See `world::Run::begin_ahead`.
    pub fn begin_ahead(&mut self,ticks:u32)->Option<world::Ahead>{
        self.run.observe(Some(timestamp));
        let ahead=self.run.begin_ahead(ticks);
        if ahead.is_none(){self.run.observe(None)}
        ahead
    }
    /// When the parts of the last tick began, in milliseconds, and when it ended.
    pub fn last_tick(&self)->[f64;7]{self.run.timing_boundaries()}
    /// Commit the next of them. False when none is left.
    pub fn take_ahead(&mut self,ahead:&mut world::Ahead)->JsResult<bool>{
        if !self.run.take_ahead(ahead).map_err(err)?{return Ok(false)}
        self.measured();self.run.observe(None);self.sync_level()?;Ok(true)
    }
    /// Whether further ticks may follow those. If not, take them all and begin anew.
    pub fn may_extend(&self,ahead:&world::Ahead)->bool{self.run.may_extend(ahead)}
    /// Begin the next tick after those.
    pub fn extend_ahead(&mut self,ahead:&mut world::Ahead)->bool{self.run.extend_ahead(ahead,1)}
    /// No further ticks follow. Those that nobody took are given up.
    pub fn end_ahead(&mut self,ahead:world::Ahead){self.run.end_ahead(ahead);self.run.observe(None)}
    /// `controls` for the tick after `begun`.
    pub fn controls_after(&mut self,begun:u32,text:&str)->JsResult<u32>{
        let input:serde_json::Value=serde_json::from_str(text).map_err(err)?;
        self.run.control_after(begun,input).map_err(err)
    }
    pub fn keeps_progress(&self)->bool{self.run.keeps_progress()}
}
impl Game{
    #[allow(dead_code)]
    pub(crate) fn gpu_params(&self,extra:Option<&std::collections::BTreeMap<String,Value>>)->[[f32;4];world::params::GPU_PARAM_SLOTS*2]{
        let seq_params=self.sequence.as_ref().and_then(world::sequence::SequencePlayer::active_params);
        if extra.is_none()&&self.preview_params.is_empty()&&seq_params.is_none(){
            return self.run.gpu_params(None);
        }
        let mut merged=seq_params.cloned().unwrap_or_default();
        for (k,v) in &self.preview_params{
            merged.insert(k.clone(),v.clone());
        }
        if let Some(overrides)=extra
            && let Some(host)=self.project.game.play.as_ref()
        {
            for (k,v) in overrides{
                if let Some(spec)=host.params.get(k)
                    && let Ok(parsed)=spec.parse_value(k,v)
                {
                    merged.insert(k.clone(),parsed);
                }
            }
        }
        self.run.gpu_params(Some(&merged))
    }
    fn set_param_value(&mut self,name:&str,value:Value)->Result<u32,String>{
        let tick=self.run.set_param(name,value)?;
        self.preview_params.remove(name);
        Ok(tick)
    }
    fn set_param_preview_value(&mut self,name:&str,value:Value)->Result<(),String>{
        let host=self.project.game.play.as_ref().ok_or("set_param_preview requires a scripted scene")?;
        let spec=host.params.get(name).ok_or_else(||format!("unknown runtime parameter {name:?}"))?;
        if !spec.allows(world::ParamSource::Host){return Err(format!("host writer not allowed for parameter {name:?}"))}
        let parsed=spec.parse_value(name,&value)?;
        self.preview_params.insert(name.to_string(),parsed);
        Ok(())
    }
}
/// What a save holds, taken at one tick.
#[wasm_bindgen]
pub struct KeptSave(world::Kept);
#[wasm_bindgen]
impl KeptSave{
    pub fn record(&self)->String{self.0.recording.clone()}
    /// The packed state for `openSave`. It needs the game no longer, so the desktop player
    /// makes it on another thread.
    pub fn state(&self,build:&str)->Vec<u8>{self.0.pack(build)}
}
#[wasm_bindgen]
impl Game{
    #[wasm_bindgen(constructor)]
    pub fn new(project:&str,code:&[u8])->JsResult<Game>{
        Self::with_navigation(project,code,&[])
    }
    pub fn with_navigation(project:&str,code:&[u8],tiles:&[u8])->JsResult<Game>{
        #[cfg(target_arch="wasm32")]
        std::panic::set_hook(Box::new(|info|web_sys::console::error_1(&info.to_string().into())));
        let project=Project::from_text(project).map_err(err)?;
        let mut run=Run::new_with_navigation(&project,code,project.game.seed,PLAYER_NONE,tiles).map_err(err)?;
        run.warm().map_err(err)?;
        let mut game=Game{renderer_epoch:scene_epoch(),base_revision:String::new(),shell_source:Default::default(),project,run,metrics:Vec::new(),monitoring:false,spans:vec![],preview_params:Default::default(),sequence:None,rearranged:None,capture_captions:None};
        game.sync_level()?;
        Ok(game)
    }
    pub fn reset(&mut self,seed:u32,seat:u8)->JsResult<()> { let current=self.edition();self.run.restart(seed,seat).map_err(err)?;self.base_revision=current;self.renderer_epoch=scene_epoch();self.preview_params.clear();self.sequence=None;self.sync_level() }
    /// Return a checked binding proposal without changing the simulation.
    pub fn bindings(&self,source:&str,overrides:&str)->JsResult<String>{
        let layout=world::parse_json(source).map_err(err)?;
        let remap=world::parse_json(overrides).map_err(err)?;
        world::controls::resolve(&layout,&remap).map(|p|p.to_string()).map_err(err)
    }
    /// Record only changes. The same sampled axis values drive a native run and
    /// the browser, including a branch taken halfway through a recording.
    pub fn controls(&mut self,text:&str)->JsResult<u32>{
        let input:serde_json::Value=serde_json::from_str(text).map_err(err)?;
        self.run.control(input).map_err(err)
    }
    /// Inspect declared runtime parameters, triggers, ranges, GPU slots and live values.
    pub fn describe_params(&self)->String{
        let preview=(!self.preview_params.is_empty()).then_some(&self.preview_params);
        self.run.describe_params(preview).to_string()
    }
    /// Return current values, sources, ticks and trigger counters.
    pub fn params(&self)->String{
        let preview=(!self.preview_params.is_empty()).then_some(&self.preview_params);
        self.run.params_snapshot(preview).to_string()
    }
    /// Record a typed runtime parameter write in the deterministic input journal for the next tick.
    pub fn set_param(&mut self,name:&str,value_json:&str)->JsResult<u32>{
        let value:Value=serde_json::from_str(value_json).map_err(err)?;
        self.set_param_value(name,value).map_err(err)
    }
    /// Apply an immediate presentation-only parameter override for paused frames without mutating committed simulation state.
    pub fn set_param_preview(&mut self,name:&str,value_json:&str)->JsResult<()>{
        let value:Value=serde_json::from_str(value_json).map_err(err)?;
        self.set_param_preview_value(name,value).map_err(err)
    }
    /// Clear one presentation-only parameter override (or all overrides when name is empty).
    pub fn clear_param_preview(&mut self,name:&str){
        if name.is_empty(){self.preview_params.clear();}else{self.preview_params.remove(name);}
    }
    /// Record a one-shot named trigger in the deterministic input journal for the next tick.
    pub fn trigger(&mut self,name:&str,detail_json:&str)->JsResult<u32>{
        let detail:Value=if detail_json.trim().is_empty(){Value::Null}else{serde_json::from_str(detail_json).map_err(err)?};
        self.run.trigger(name,detail).map_err(err)
    }
    pub fn game_camera(&self,alpha:f32)->String{
        if let Some(sample)=self.sequence.as_ref().and_then(|s|s.last_sample.as_ref()){
            return json!(sample.camera).to_string();
        }
        self.run.state.play.as_ref().map(|g|json!(g.camera_across(alpha.clamp(0.,1.),self.run.origin_moved().as_ref())).to_string()).unwrap_or("null".into())
    }
    /// The game's cameras that were cut after tick `shown` and before the present one, as `camera`,
    /// `views` (places in the list) and `targets`. A player that drew tick `shown` last restarts
    /// their histories, since no picture has shown those cuts. Empty when there are none.
    pub fn missed_cuts(&self,shown:i32)->String{
        let play=self.run.state.play.as_ref().filter(|_|self.sequence.is_none());
        play.map(|g|g.missed_cuts(shown.max(0) as u32,self.run.state.tick)).filter(|c|!c.is_empty()).map(|c|json!(c).to_string()).unwrap_or_default()
    }
    /// The local players' cameras for a display of `width` by `height`, as
    /// renderer views with their screen areas. Empty when the game shows one camera.
    pub fn game_views(&self,alpha:f32,width:u32,height:u32)->String{
        let Some(g)=self.run.state.play.as_ref().filter(|_|self.sequence.is_none())else{return "[]".into()};
        let views=g.seat_views_across(alpha.clamp(0.,1.),self.run.origin_moved().as_ref());
        let rects=crate::lens::split(views.len(),[width,height]);
        json!(views.iter().zip(rects).map(|(v,rect)|{
            let mut row=json!({"eye":v.eye,"target":v.target,"fov":v.fov,"roll":v.roll,"cut":v.cut,"rect":rect});
            if let Some(n)=v.near_meters{row["nearMeters"]=json!(n)}
            if let Some(f)=v.far_meters{row["farMeters"]=json!(f)}
            if let Some(vf)=v.viewmodel_fov{row["viewmodelFov"]=json!(vf)}
            if let Some(vn)=v.viewmodel_near_meters{row["viewmodelNearMeters"]=json!(vn)}
            if let Some(vm)=v.viewmodel{row["viewmodel"]=json!(vm)}
            row
        }).collect::<Vec<_>>()).to_string()
    }
    /// Interpolated render-to-texture cameras for the current frame. Empty JSON
    /// object when the scene has no RenderTarget components.
    pub fn game_render_targets(&self,alpha:f32)->String{
        json!(self.monitors(alpha)).to_string()
    }
    pub(crate) fn monitors(&self,alpha:f32)->std::collections::BTreeMap<String,world::RenderTargetState>{
        self.run.state.play.as_ref().map(|g|g.render_targets_across(alpha,self.run.origin_moved().as_ref())).unwrap_or_default()
    }
    /// Load a v1 film sequence for real-time playback, scrubbing, and parameter/camera evaluation.
    pub fn load_sequence(&mut self,text:&str)->JsResult<String>{
        let seq:world::sequence::Sequence=world::parse_json(text).map_err(err)?;
        let mut player=world::sequence::SequencePlayer::load(&self.project,seq).map_err(err)?;
        player.seek_frame(&self.project,&mut self.run,0.0).map_err(err)?;
        self.sync_level()?;
        let status=player.status().to_string();
        self.sequence=Some(player);
        Ok(status)
    }
    pub fn sequence_play(&mut self)->JsResult<String>{
        let player=self.sequence.as_mut().ok_or_else(||err("no sequence loaded"))?;
        player.play();
        Ok(player.status().to_string())
    }
    pub fn sequence_pause(&mut self)->JsResult<String>{
        let player=self.sequence.as_mut().ok_or_else(||err("no sequence loaded"))?;
        player.pause();
        Ok(player.status().to_string())
    }
    pub fn sequence_set_speed(&mut self,rate:f64)->JsResult<String>{
        let player=self.sequence.as_mut().ok_or_else(||err("no sequence loaded"))?;
        player.set_speed(rate).map_err(err)?;
        Ok(player.status().to_string())
    }
    pub fn sequence_set_looping(&mut self,looping:bool)->JsResult<String>{
        let player=self.sequence.as_mut().ok_or_else(||err("no sequence loaded"))?;
        player.set_looping(looping);
        Ok(player.status().to_string())
    }
    pub fn sequence_seek(&mut self,seconds:f64)->JsResult<String>{
        let player=self.sequence.as_mut().ok_or_else(||err("no sequence loaded"))?;
        let sample=player.seek_seconds(&self.project,&mut self.run,seconds).map_err(err)?;
        self.sync_level()?;
        Ok(sample.to_json().to_string())
    }
    pub fn sequence_seek_frame(&mut self,frame:f64)->JsResult<String>{
        let player=self.sequence.as_mut().ok_or_else(||err("no sequence loaded"))?;
        let sample=player.seek_frame(&self.project,&mut self.run,frame).map_err(err)?;
        self.sync_level()?;
        Ok(sample.to_json().to_string())
    }
    pub fn sequence_step(&mut self,dt_seconds:f64)->JsResult<String>{
        let player=self.sequence.as_mut().ok_or_else(||err("no sequence loaded"))?;
        let sample=player.step(&self.project,&mut self.run,dt_seconds).map_err(err)?;
        self.sync_level()?;
        Ok(sample.to_json().to_string())
    }
    pub fn sequence_status(&self)->String{
        match &self.sequence{
            Some(player)=>player.status().to_string(),
            None=>json!({"loaded":false}).to_string(),
        }
    }
    pub fn sequence_clear(&mut self){
        self.sequence=None;
    }
    pub fn command(&mut self,text:&str)->JsResult<u32>{
        let cmd:Command=world::parse_json(text).map_err(err)?;
        self.run.enqueue(cmd).map_err(err)
    }
    pub fn advance(&mut self,ticks:u32)->JsResult<u32>{let tick=self.run.advance(ticks).map_err(err)?;self.sync_level()?;Ok(tick)}
    /// Real-time frame batch. The regular bulk advance path stays independent of observation.
    pub fn advance_profiled(&mut self,n:u32)->JsResult<u32>{
        self.run.observe(Some(timestamp));
        for _ in 0..n.min(30){
            if self.ended(){break}
            let result=self.run.step();
            if let Err(reason)=result{self.run.observe(None);return Err(err(reason))}
            self.measured();
        }
        self.run.observe(None);self.sync_level()?;Ok(self.tick())
    }
    fn measured(&mut self){
        if self.monitoring&&self.spans.len()<8*384{
            self.spans.push(self.tick()as f64);
            self.spans.extend_from_slice(&self.run.timing_boundaries());
        }
        if self.metrics.len()<7*384{self.metrics.extend_from_slice(&self.run.timing());}
    }
    pub fn instrument(&mut self,enabled:bool){self.monitoring=enabled;self.run.instrument(enabled)}
    pub fn tick_spans(&mut self)->Vec<f64>{std::mem::take(&mut self.spans)}
    pub fn metric_samples(&mut self)->String{self.run.drain_metrics().to_string()}
    pub fn timings(&mut self)->Vec<f32>{std::mem::take(&mut self.metrics)}
    pub fn tick(&self)->u32{self.run.state.tick}
    pub fn edition(&self)->String{self.run.revision_at(&self.base_revision).to_owned()}
    #[wasm_bindgen(js_name=settledPoseOps)]
    pub fn settled_pose_ops(&self)->String{
        serde_json::to_string(&self.run.settled_pose_ops()).unwrap_or_else(|_|"[]".into())
    }
    #[wasm_bindgen(js_name=swapScene)]
    pub fn swap_scene(&mut self,project_json:&str,from_rev:&str,to_rev:&str,pose_mode:&str)->JsResult<String>{
        let next_project=Project::from_text(project_json).map_err(err)?;
        let mode=world::PoseMode::parse(pose_mode).map_err(err)?;
        let (epoch,baked_ops)=self.run.swap_scene(&next_project,from_rev,to_rev,mode).map_err(err)?;
        let project=self.run.template().clone();
        self.rearranged=world::rearranged::Rearranged::between(&self.project,&project);
        self.project=project;
        self.shell_source=Default::default();
        // Particles and the like go on when only some objects moved.
        if self.rearranged.is_none(){self.renderer_epoch=scene_epoch();}
        self.sync_level()?;
        Ok(json!({"tick":self.tick(),"rearranged":self.rearranged.is_some(),"epoch":epoch,"poseMode":mode,"bakedOps":baked_ops}).to_string())
    }
    #[wasm_bindgen(js_name=reloadProgram)]
    pub fn reload_program(&mut self,project_json:&str,code:&[u8],from_rev:&str,to_rev:&str)->JsResult<String>{
        let next_project=Project::from_text(project_json).map_err(err)?;
        let epoch=self.run.reload_program(&next_project,code,from_rev,to_rev).map_err(err)?;
        self.project=self.run.template().clone();
        self.shell_source=Default::default();
        self.sync_level()?;
        Ok(json!({"tick":self.tick(),"epoch":epoch}).to_string())
    }
    pub fn horizon(&self)->u32{self.run.horizon}
    pub fn ended(&self)->bool{self.run.state.result.is_some()}
    pub fn seat(&self)->u8{self.run.state.player}
    /// Go on from what another run of the same recording had saved. See `Run::resume`.
    pub fn resume(&mut self,saved:&[u8])->JsResult<()>{self.run.resume(saved).map_err(err)?;self.sync_level()}
    /// The tick that `seek` would replay from to reach `tick`.
    pub fn nearest(&self,tick:u32)->u32{self.run.nearest(tick)}
    pub fn seek(&mut self,tick:u32)->JsResult<u32>{let tick=self.run.seek(tick).map_err(err)?;self.sync_level()?;Ok(tick)}
    pub fn restore(&mut self,text:&str)->JsResult<()>{
        let r:Recording=world::parse_json(text).map_err(err)?;
        self.run.restore_known(&r).map_err(err)?;self.renderer_epoch=scene_epoch();self.preview_params.clear();self.sync_level()
    }
    /// Hand the stored progress of the player to the game, on its next live tick.
    #[wasm_bindgen(js_name=offerProgress)]
    pub fn offer_progress(&mut self,text:&str)->JsResult<()>{
        self.run.offer_progress(world::parse_json(text).map_err(err)?).map_err(err)
    }
    /// What the game wants stored since the last call, or nothing. See `Run::take_progress`.
    #[wasm_bindgen(js_name=takeProgress)]
    pub fn take_progress(&mut self)->Option<String>{self.run.take_progress().map(|v|v.to_string())}
    /// The recording and the state at its end, for a save that opens at once.
    pub fn keep(&self)->JsResult<KeptSave>{Ok(KeptSave(self.run.keep().map_err(err)?))}
    /// Only the state, for a journal that has the recording itself.
    pub fn keep_state(&self)->JsResult<KeptSave>{Ok(KeptSave(self.run.keep_state().map_err(err)?))}
    pub fn save(&self)->String{self.run.recording_text()}
    /// What was played after a tick, for a journal. See `Run::stretch`.
    pub fn stretch(&self,after:u32)->String{serde_json::to_string(&self.run.stretch(after)).unwrap()}
    pub fn status(&self)->String{serde_json::to_string(&self.run.inspect()).unwrap()}
    /// Configured simulation/geometry/particle budgets alongside live and peak usage for F1 telemetry.
    #[wasm_bindgen(js_name=budgetTelemetry)]
    pub fn budget_telemetry(&self)->String{self.run.budget_telemetry().to_string()}
    pub fn digest(&self)->String{self.run.state.digest()}
    pub fn events(&self,from:usize)->String{
        let events=&self.run.events;
        serde_json::to_string(&events[from.min(events.len())..]).unwrap()
    }
    pub fn receipts(&self)->String{serde_json::to_string(&self.run.receipts).unwrap()}
    /// Read-only static-world character controller step for client-side prediction
    /// in Server-Projected multiplayer. Never mutates `world::State` or digests.
    #[wasm_bindgen(js_name = predictMove)]
    pub fn predict_move(&self, request_json: &str) -> JsResult<String> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct PredictMoveRequest {
            translation: [f32; 3],
            #[serde(default = "default_identity")]
            rotation: [f32; 4],
            displacement: [f32; 3],
            #[serde(default)]
            entity_id: Option<String>,
            #[serde(default)]
            radius: Option<f32>,
            #[serde(default)]
            half_height: Option<f32>,
            #[serde(default)]
            step_height: Option<f32>,
            #[serde(default)]
            snap_distance: Option<f32>,
            #[serde(default)]
            max_slope_degrees: Option<f32>,
            #[serde(default)]
            max_slides: Option<u8>,
            #[serde(default)]
            ignore: Option<String>,
            #[serde(default = "default_true_flag")]
            static_only: bool,
        }
        fn default_identity() -> [f32; 4] { [0., 0., 0., 1.] }
        fn default_true_flag() -> bool { true }

        let req: PredictMoveRequest = world::parse_json(request_json).map_err(err)?;
        let play = self.run.state.play.as_ref().ok_or_else(|| err("predictMove requires an active scripted world"))?;
        let base_body = req
            .entity_id
            .as_deref()
            .and_then(|id| play.physics.body(id).cloned())
            .unwrap_or_else(|| world::physics::Body {
                kind: world::BodyKind::Kinematic,
                shape: world::physics::Shape::Capsule {
                    radius: req.radius.unwrap_or(0.35).clamp(0.05, 5.0),
                    half_height: req.half_height.unwrap_or(0.55).clamp(0.0, 10.0),
                },
                ..Default::default()
            });
        let mut move_req = world::physics::CharacterMove {
            displacement: req.displacement,
            carry: false,
            ..Default::default()
        };
        if let Some(v) = req.step_height { move_req.step_height = v; }
        if let Some(v) = req.snap_distance { move_req.snap_distance = v; }
        if let Some(v) = req.max_slope_degrees { move_req.max_slope_degrees = v; }
        if let Some(v) = req.max_slides { move_req.max_slides = v; }
        let ignore = req.ignore.as_deref().or(req.entity_id.as_deref());
        let moved = play
            .physics
            .predict_character_step(
                self.project.game.terrain(),
                &base_body,
                req.translation,
                req.rotation,
                &move_req,
                ignore,
                req.static_only,
            )
            .map_err(err)?;
        Ok(serde_json::to_string(&moved).unwrap())
    }
    /// Select just the poses needed for a live, read-only trajectory sample.
    pub fn motion_sample(&self,ids:&str,alpha:f32)->JsResult<String>{
        let ids:Vec<String>=world::parse_json(ids).map_err(err)?;
        if ids.len()>16{return Err(err("at most 16 selected actors"))}
        let s=&self.run.state;
        let mut actors=serde_json::Map::new();
        let mut sample=json!({"tick":s.tick});
        if let Some(g)=&s.play{
            sample["input"]=json!(g.controls.iter().map(|(k,v)|(k,*v as f64/1000.)).collect::<std::collections::BTreeMap<_,_>>());
            sample["camera"]=json!(g.camera.interpolated(&g.previous_camera,alpha));
            for k in &ids{
                if g.sdk.as_ref().is_some_and(|sdk|!sdk.members.contains_key(k)){continue}
                let Some(pose)=s.presentation(k,alpha)else{continue};
                let mut data=json!({"translation":pose.translation,"rotation":pose.rotation,"visible":pose.visible,"clip":pose.clip,
                    "seconds":pose.seconds,"animation":pose.animation});
                if let Some(b)=g.physics.pose(k){
                    data["bodyVelocity"]=json!(b.velocity);data["grounded"]=json!(b.grounded);
                }
                actors.insert(k.clone(),data);
            }
        }
        sample["actors"]=Value::Object(actors);
        Ok(sample.to_string())
    }
    pub fn ledger(&self)->String{serde_json::to_string(&self.run.state).unwrap()}
    pub fn hud(&self)->String{self.run.hud().to_string()}
}
#[wasm_bindgen]
impl Game {
  /// Ground heights for UI ray picks. Physics and pose solving use the source function.
  pub fn terrain(&self)->Vec<f32>{
      let mut data=Vec::with_capacity(257*257);
      for row in -128..=128{for col in -128..=128{
          data.push(self.project.game.terrain().height(col as f32*0.5,row as f32*0.5))
      }}
      data
  }
}
impl Game{
    /// What `hud` says, for a caller that needs no text of it.
    pub fn hud_value(&self)->serde_json::Value{self.run.hud()}
}
#[cfg(feature="verification")]
pub mod verify_hooks {
    pub use crate::cascades::{
        Action, CASCADES, CascadeCache, DynamicKey, Frustum, Plan as CascadePlan, StaticKey,
        matrix as cascade_matrix, reach as cascade_reach,
    };
    pub use crate::lighting::clusters::{
        Clusters, Layout as ClusterLayout, MAX_LAMPS, MAX_MESH_LAMPS_PER_CELL,
    };
    pub use crate::quality::{
        AMBIENT_OCCLUSION, LIGHT_CLUSTERS, LOCAL_MAPS, MESH_TRACING, Overrides as QualityOverrides,
        Quality, SOFT_SHADOWS, VIS_BUFFER,
    };
    pub use crate::residency::{Admission, Demand, Entry as ResidencyEntry, HOLD, Move, Pool, Residency};
    pub use crate::shadow_cache::{Budget as ShadowCacheBudget, Policy as ShadowCachePolicy};
    pub use crate::shadows::{
        Budget as LocalShadowBudget, Tile as LocalShadowTile, Tiles as LocalShadowTiles,
        View as LocalShadowView,
    };
    pub use crate::tier::Tier;
}
#[cfg(test)]
mod param_preview_tests {
    use super::*;
    #[test]
    fn rejected_set_param_preserves_paused_preview() {
        let mut p = world::fixtures::example();
        let mut play = world::Play::default();
        play.params.insert(
            "fuse.progress".into(),
            serde_json::from_value(json!({"type":"number","default":0.0,"min":0.0,"max":1.0,"slot":0})).unwrap(),
        );
        p.game.play = Some(play);
        p.game.terrain = Some(world::Terrain::default());
        p.kits.clear();
        p.game.requirements.clear();
        p.scene = serde_json::from_value(json!({
            "schema": 1,
            "scene": p.game.scene,
            "entities": [
                {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
                {"id":"mover","name":"Actor","components":{"Driver":{}}}
            ]
        })).unwrap();
        let src = "return {step(f){return {state:{p:f.params['fuse.progress']}}}}";
        p.scripts.insert(p.game.rules.clone(), src.into());
        let code = world::cook_rules(src).unwrap();
        let run = Run::new(&p, &code, p.game.seed, 0).unwrap();
        let mut game = Game {
            renderer_epoch: scene_epoch(),
            base_revision: String::new(),
            shell_source: Default::default(),
            project: p,
            run,
            metrics: Vec::new(),
            monitoring: false,
            spans: Vec::new(),
            preview_params: Default::default(),
            sequence: None,
            rearranged: None,
            capture_captions: None,
        };
        let initial_rec = game.save();
        game.set_param_preview_value("fuse.progress", json!(0.75)).unwrap();
        // Rejecting an out-of-range set_param must keep the valid preview intact.
        assert!(game.set_param_value("fuse.progress", json!(2.0)).unwrap_err().contains("exceeds max"));
        let desc: Value = serde_json::from_str(&game.describe_params()).unwrap();
        assert!((desc["params"]["fuse.progress"]["value"].as_f64().unwrap() - 0.75).abs() < 1e-6);
        assert_eq!(desc["params"]["fuse.progress"]["source"], "preview");
        assert!((game.gpu_params(None)[0][0] - 0.75).abs() < 1e-6);
        assert_eq!(game.save(), initial_rec);
        // A valid set_param clears the preview and enqueues for tick 1.
        assert_eq!(game.set_param_value("fuse.progress", json!(1.0)).unwrap(), 1);
        assert!(game.preview_params.is_empty());
    }

    #[test]
    fn predict_move_collides_with_static_wall_and_preserves_state_digest() {
        let mut p = world::fixtures::example();
        p.game.play = Some(world::Play::default());
        p.game.terrain = Some(world::Terrain::default());
        p.kits.clear();
        p.game.requirements.clear();
        p.scene = serde_json::from_value(json!({
            "schema": 1,
            "scene": p.game.scene,
            "entities": [
                {"id":"camera","name":"Cam","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
                {"id":"floor","name":"Floor","components":{
                    "Transform":{"translation":[0,-0.5,0]},
                    "Body":{"kind":"static","shape":{"type":"box","halfExtents":[10,0.5,10]}}
                }},
                {"id":"wall","name":"Wall","components":{
                    "Transform":{"translation":[1.0,2.0,0]},
                    "Body":{"kind":"static","shape":{"type":"box","halfExtents":[0.5,2.0,4.0]}}
                }}
            ]
        })).unwrap();
        let src = "return {step(f){return {}}}";
        p.scripts.insert(p.game.rules.clone(), src.into());
        let code = world::cook_rules(src).unwrap();
        let run = Run::new(&p, &code, p.game.seed, 0).unwrap();
        let game = Game {
            renderer_epoch: scene_epoch(),
            base_revision: String::new(),
            shell_source: Default::default(),
            project: p,
            run,
            metrics: Vec::new(),
            monitoring: false,
            spans: Vec::new(),
            preview_params: Default::default(),
            sequence: None,
            rearranged: None,
            capture_captions: None,
        };
        let digest_before = game.digest();
        let raw = game
            .predict_move(&json!({
                "translation": [0.0, 0.9, 0.0],
                "displacement": [0.4, 0.0, 0.25],
                "radius": 0.35,
                "halfHeight": 0.55
            }).to_string())
            .unwrap();
        let moved: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(moved["blocked"], true);
        assert!(moved["translation"][0].as_f64().unwrap() <= 0.16);
        assert!(moved["translation"][2].as_f64().unwrap() > 0.20);
        assert_eq!(game.digest(), digest_before);
    }
}
