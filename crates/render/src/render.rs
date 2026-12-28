use art::{*,scene::{Manifest,BoxProxy,Radiance}};
use wgpu::{self as w,BindGroup,Buffer,Device,Queue,RenderPipeline,ComputePipeline,TextureFormat};
use std::sync::{Arc,Mutex};
use crate::post::Mail;
use super::{Game,JsResult,err,gpu::*,rig::{Sight,View},lighting::{Frame,Transport,shadow_matrix},stream::Resources};
use wasm_bindgen::prelude::*;
use serde::Deserialize;
#[path="cinema.rs"]
mod cinema;
#[path="film_history.rs"]
mod film_history;
#[path="survey.rs"]mod survey;
#[path="display_samples.rs"]mod display_samples;
#[path="presentation.rs"]mod presentation;
#[path="graphics.rs"]mod graphics;
#[path="custom_pipelines.rs"]mod custom_pipelines;
#[path="frame_graph.rs"]mod frame_graph;
use frame_graph::{Journal,Pass};
#[path="gas.rs"]pub(crate) mod gas;
#[path="medium.rs"]mod medium;
#[path="local_shadow.rs"]mod local_shadow;
#[path="distant_shadow.rs"]mod distant_shadow;
pub(crate) use distant_shadow::ShadowState;
#[path="diagnostics.rs"]pub(crate) mod diagnostics;
#[path="cluster_audit.rs"]mod cluster_audit;
#[path="scene_order.rs"]mod scene_order;
#[path="views.rs"]mod views;
#[path="rtt.rs"]mod rtt;
use crate::lens::Lens;
use super::quality;
use crate::surfaces::{Kind,Kinds};
use crate::behind::Share;
#[path = "surfaces_later.rs"]
mod later;
#[cfg(all(target_arch="wasm32",target_feature="atomics"))]
#[path = "web_pages.rs"]
mod web_pages;
use later::{cloudy,lit_ground,possible};
#[path="level_render.rs"]
mod level_render;
#[path="replacement.rs"]
mod replacement;
#[path="far_field.rs"]
mod far_field;
pub use far_field::stream_archive::StreamArchive;
#[cfg(not(target_arch="wasm32"))]
#[path="native.rs"]
pub mod native;
#[cfg(not(target_arch="wasm32"))]
pub use level_render::PreparedLevel;
use serde_json::{json,Value};

/// Timestamp pair of the cut that the sun's cascades draw.
const CASTER_PAIR:usize=13;

#[derive(Deserialize)]
#[serde(default,rename_all="camelCase",deny_unknown_fields)]
struct Camera{
    // World-space point for the diffuse field shared by all displayed views.
    probe_target:Option<[f32;3]>,
    // Only the gameplay worker runs the arm. Direct draws retain full camera control.
    #[serde(rename="arm")] _arm:Option<serde::de::IgnoredAny>,
    // For the mixer, which reads the same camera.
    #[serde(rename="gains")] _gains:Option<serde::de::IgnoredAny>,
    /// What is up in the picture before `roll` turns it.
    up:Option<[f32;3]>,
    /// Near and far planes in metres along a single live camera's view axis.
    clip:Option<[f64;2]>,
    grade:Option<world::grading::Grade>,optics:Option<world::grading::Optics>,
    shading:quality::Overrides,
    // Presentation-only preferences. Absent means automatic, zero disables
    // static backups without changing shadow fidelity or cadence.
    #[serde(rename="shadowCacheMiB")] shadow_cache_mib:Option<u32>,
    #[serde(rename="gpuBudgetMiB")] gpu_budget_mib:Option<u32>,
    cluster_error:Option<f32>,cluster_error_scale:Option<f32>,cluster_depth:bool,
    eye:[f32;3],target:[f32;3],fov:f32,roll:f32,seconds:f32,alpha:f32,scale:Option<f32>,
    near_meters:Option<f32>,far_meters:Option<f32>,
    viewmodel_fov:Option<f32>,viewmodel_near_meters:Option<f32>,viewmodel:Option<bool>,
    mask:[u32;4],cut:bool,audit:bool,focus:f32,debug:u32,gi:u32,rays:u32,
    lights:Option<Vec<Radiance>>,boxes:Vec<BoxProxy>,film_lights:Vec<crate::lamps::Cue>,
    sun:Option<[f32;3]>,strength:Option<f32>,rain:Option<f32>,fog:Option<f32>,clouds:Option<f32>,
    exposure:Option<f32>,wind:Option<f32>,effects:bool,jitter:bool,clear_gi:bool,
    /// Work on the bounce light and the shadows it needs alone, faster than play could afford,
    /// and draw no picture. A still does so until `light_settling` says no.
    settle:bool,
    /// A frame of a live player. Its `cut` and `clearGi` follow a resize or a quality change,
    /// which must not restart what is moving. Films and stills start afresh with them.
    live:bool,
    /// Opt-in per-cascade sun shadow caster attribution for diagnostics and Studio.
    shadow_attribution:bool,
    /// Freeze the sampled sun shadow attribution snapshot while inspecting or orbiting.
    freeze_shadow_attribution:bool,
    /// Find the virtual tiles this view needs, shade nothing and leave the picture on screen.
    tiles_only:bool,
    film_shift:[f32;2],film_up:Option<[f32;3]>,film_clip:Option<[f64;2]>,film_actors:std::collections::BTreeMap<String,Value>,film_params:std::collections::BTreeMap<String,Value>,film_previous:bool,
    /// Films and stills: the run of `filmSimulationStep` calls whose cloth, hair and particles this shows.
    film_run:Option<cinema::Run>,
    /// Films and stills: the run of `filmHistoryStep` calls whose plugins this shows.
    film_history:Option<cinema::Run>,
    #[cfg(target_arch="wasm32")]live_view:Option<diagnostics::LiveView>,
    /// Cameras of a multi-view frame. The first replaces eye, target, fov and roll above.
    views:Vec<Lens>,
    /// Headset eyes in the session's reference space, placed at eye and
    /// target. Draws one view per eye and replaces `views`.
    stereo:Vec<crate::stereo::Eye>,
    /// Presentation-only yaw/pitch preview for high-refresh-rate mouse look.
    look_preview:Option<crate::presentation_preview::LookPreview>,
    /// Presentation-only fresh XR hand/controller poses for 90/120 Hz late-latching.
    xr_hands:Option<crate::presentation_preview::XrHandsPreview>,
    /// Optional per-frame overrides for scene `RenderTarget` secondary cameras.
    render_targets:std::collections::BTreeMap<String,world::RenderTargetState>,
    /// Objects that a hand holds in the editor, for this picture alone.
    held:Vec<crate::visual::placed::HeldPose>,
}
impl Default for Camera{
    fn default()->Self{Self{eye:[0.,52.,59.],target:[0.,0.,0.],fov:49.,roll:0.,seconds:0.,alpha:1.,scale:None,near_meters:None,far_meters:None,
      viewmodel_fov:None,viewmodel_near_meters:None,viewmodel:None,
      grade:None,optics:None,_arm:None,_gains:None,up:None,clip:None,probe_target:None,shading:Default::default(),shadow_cache_mib:None,gpu_budget_mib:None,cluster_error:None,cluster_error_scale:None,cluster_depth:true,
      mask:[0;4],cut:false,audit:false,focus:0.,debug:0,gi:0,rays:0,lights:None,boxes:vec![],film_lights:vec![],
      sun:None,strength:None,rain:None,fog:None,clouds:None,exposure:None,wind:None,effects:true,jitter:true,clear_gi:false,settle:false,live:false,tiles_only:false,film_run:None,film_history:None,shadow_attribution:false,freeze_shadow_attribution:false,film_shift:[0.;2],film_up:None,film_clip:None,film_actors:Default::default(),film_params:Default::default(),film_previous:false,views:vec![],stereo:vec![],look_preview:None,xr_hands:None,render_targets:Default::default(),held:vec![],
      #[cfg(target_arch="wasm32")]live_view:None}}
}
struct VisualPrograms{
    shadow:[RenderPipeline;2],coverage:[RenderPipeline;2],solid_coverage:RenderPipeline,
}
/// One of the pipelines that only some scenes draw with.
fn kind_pipeline(d:&Device,module:&w::ShaderModule,kind:Kind,signals:&opaque::Demand,features:ForwardFeatures)->RenderPipeline{
    let (formats,lit)=(signals.formats(),signals.lit_vertex());
    let (vs,fs)=match kind{
        Kind::Solid=>(lit,"model_surface"),
        // Pieces with a relief map, and eyes, which read more of the material.
        Kind::Deep=>(lit,"deep_surface"),
        // Opaque skin, and opaque hair. The lighting of each is a large share of the
        // surface shader, and a program that holds it runs slower on every surface,
        // so `Solid` is compiled without both and neither holds the other's.
        Kind::Living=>(lit,"living_surface"),
        Kind::Hair=>(lit,"hair_surface"),
        // Whatever else wears a clear coat.
        Kind::Coat=>(lit,"coat_surface"),
        // Most glass and most faded pieces need none of what the last four hold.
        Kind::Sheer=>return forward_surface(d,module,"visual","transparent_plain",&opaque::VEILED,features),
        Kind::Blend=>return forward_surface(d,module,"visual","transparent",&opaque::VEILED,features),
        // Alpha-blends RGB over the composed HDR target while preserving the
        // alpha distance channel untouched.
        Kind::ViewmodelBlend=>return viewmodel_blend(d,module,formats,features),
        // Full-screen Visibility Buffer material + depth resolve pass.
        Kind::Resolve=>("fullscreen","vis_resolve"),
        Kind::Clouds|Kind::LitGround|Kind::Cloth=>unreachable!("these have shader modules of their own"),
    };
    forward_surface(d,module,vs,fs,formats,features)
}
#[path = "opaque.rs"]
pub(crate) mod opaque;
pub(crate) use opaque::{Layer,in_turn,layers};
// Surface pipelines are specialized from the material layout. An editor
// swap introducing a new tier can replace this group alone.
// Base `SurfacePrograms` contains ZERO custom Master Material WGSL, ZERO `@binding(16)`,
// and NEVER rebuilds when custom Master Materials are added, edited, or removed.
struct SurfacePrograms{
    detail:bool,
    rtt:bool,
    #[cfg_attr(target_arch="wasm32",allow(dead_code))]
    ray_queries:bool,
    signals:opaque::Demand,
    forward:ForwardFeatures,
    /// `custom_resolve`, and the passes before it that find out about the light.
    custom_resolve:std::sync::OnceLock<(RenderPipeline,[RenderPipeline;3])>,
    visuals:Option<VisualPrograms>,
    fixed:[RenderPipeline;2],
    coverage:[RenderPipeline;2],sky:RenderPipeline,scenery:RenderPipeline,
    /// Collects the virtual tiles that the coverage pass asked for.
    pub(crate) gather:Option<ComputePipeline>,
    /// The module of every pipeline here, for the kinds compiled later and lazy `custom_resolve`.
    lighting:w::ShaderModule,
    kinds:[Option<RenderPipeline>;Kind::ALL.len()],
}
fn resolve_pipelines(d:&Device,lighting:&w::ShaderModule,formats:&[w::TextureFormat],forward:ForwardFeatures)->(RenderPipeline,[RenderPipeline;3]){
    (crate::gpu::custom_resolve(d,lighting,formats,forward),
     std::array::from_fn(|i|crate::gpu::told_light(d,lighting,crate::custom_gbuf::LIGHT_PASSES[i].0,&crate::custom_gbuf::light_formats(i),forward)))
}
impl SurfacePrograms{
 fn kind(&self,kind:Kind)->Option<&RenderPipeline>{self.kinds[kind as usize].as_ref()}
 /// The kinds this group has compiled.
 fn held(&self)->Kinds{
    let mut held=Kinds::default();
    for kind in Kind::ALL{held.add(kind,self.kind(kind).is_some())}
    held
 }
 #[allow(clippy::too_many_arguments)]
 fn new(d:&Device,models:bool,spec:Option<&world::graphics::Graph>,signals:opaque::Demand,forward:ForwardFeatures,detail:bool,rtt:bool,wanted:Kinds,want_custom_resolve:bool)->Self{
    let src=signals.link(graphics::forward(spec,detail,signals.feedback,rtt));
    let attachments=signals.formats();
    let coverage_writes=signals.ids||signals.material_ids||signals.feedback;
    let build=|lighting:&w::ShaderModule|{
       (
          models.then(||VisualPrograms{
              shadow:std::array::from_fn(|i|raster(d,lighting,["visual_near","visual_far"][i],Some("visual_cutout"),&[],true)),
              coverage:std::array::from_fn(|i|raster(d,lighting,"visual",Some(["coverage","id_coverage"][i]),attachments,true)),
               solid_coverage:if coverage_writes{raster(d,lighting,"visual",Some("solid_coverage"),attachments,true)}else{raster(d,lighting,"visual_depth",Some("solid_depth"),attachments,true)},
           }),
          [raster(d,lighting,"terrain_near",Some("cutout"),&[],true),raster(d,lighting,"terrain_far",Some("cutout"),&[],true)],
          std::array::from_fn(|i|raster(d,lighting,"scenery",Some(if i==1{"id_coverage"}else{"coverage"}),attachments,true)),
          raster(d,lighting,"fullscreen",Some("sky"),attachments,true),
          forward_surface(d,lighting,"scenery","surface",attachments,forward),
          lighting.clone(),
          Kind::ALL.map(|kind|(wanted.has(kind)&&!matches!(kind,Kind::Clouds|Kind::LitGround|Kind::Cloth)&&(models||!Kinds::MODELS.has(kind))).then(||kind_pipeline(d,lighting,kind,&signals,forward))),
          want_custom_resolve.then(||resolve_pipelines(d,lighting,attachments,forward)),
       )
    };
    #[cfg(not(target_arch="wasm32"))]
    let ((visuals,fixed,coverage,sky,scenery,lighting,kinds,initial_custom_resolve),ray_queries)=crate::pipeline_batch::together(d,||crate::ray_query::forward_module_and_build(d,&src,&build));
    #[cfg(target_arch="wasm32")]
    let ((visuals,fixed,coverage,sky,scenery,lighting,kinds,initial_custom_resolve),ray_queries)=(build(&shader(d,"forward lighting",&src,true)),false);
    let custom_resolve=std::sync::OnceLock::new();
    if let Some(pipe)=initial_custom_resolve{let _=custom_resolve.set(pipe);}
    let gather=signals.feedback.then(||crate::materials::tiles::gather(d));
    Self{detail,rtt,ray_queries,signals,forward,custom_resolve,visuals,fixed,coverage,sky,scenery,lighting,kinds,gather}
 }
 pub(super) fn custom_resolve(&self,d:&Device)->&(RenderPipeline,[RenderPipeline;3]){
    self.custom_resolve.get_or_init(||resolve_pipelines(d,&self.lighting,self.signals.formats(),self.forward))
 }
 pub(super) fn custom_resolve_ready_pipe(&self)->Option<&RenderPipeline>{
    self.custom_resolve.get().map(|p|&p.0)
 }
 pub(super) fn custom_resolve_ready(&self)->bool{
    self.custom_resolve.get().is_some()
 }
}
impl std::ops::Deref for Programs{
    type Target=SurfacePrograms;
    fn deref(&self)->&Self::Target{&self.surface}
}
struct Programs{
    surface:SurfacePrograms,
    custom:custom_pipelines::CustomPipelineCache,
    forward:ForwardFeatures,
    signals:opaque::Demand,
    graph:graphics::Modules,
    clouds:crate::clouds::CloudPrograms,blits:local_shadow::Blits,sun_tiles:crate::sun_tiles::Programs,
    vis:crate::visbuffer::VisPrograms,
    medium:ComputePipeline,medium_integrate:ComputePipeline,particles:crate::particles::ParticlePrograms,select:scene_order::Stages,behind:crate::behind::Stages,update:ComputePipeline,pyramid:ComputePipeline,reduce:ComputePipeline,
    contact_half:ComputePipeline,contact_filter:ComputePipeline,ssgi_half:ComputePipeline,ssgi_filter:ComputePipeline,bloom:crate::bloom::Programs,hist_build:ComputePipeline,hist_adapt:ComputePipeline,
    vel_tile:ComputePipeline,vel_neighbor:ComputePipeline,dof_dilate:ComputePipeline,
    particle_overlay:RenderPipeline,present_aloft:RenderPipeline,
    compose:RenderPipeline,temporal:crate::temporal::Temporal,spatial:RenderPipeline,motion_blur:RenderPipeline,dof_prefilter:RenderPipeline,dof_bokeh:RenderPipeline,present:RenderPipeline,scene_mip:RenderPipeline,scene_first:RenderPipeline,scene_level:RenderPipeline,rtt_blit:RenderPipeline,
    /// Spreads diffuse light under skin. Present with its attachment.
    skin:Option<RenderPipeline>,
    /// Streamed ground under lamps, from the first lamp on.
    /// Streamed ground and distant models without lamps, and with them.
    ground:Option<far_field::Pipelines>,
    lit_ground:Option<far_field::Pipelines>,
    /// Reflections of glossy surfaces. Present with their attachment.
    glossy:Option<crate::glossy::Programs>,
    /// Those of cloth and hair, once a level had some or one that has them is
    /// on its way. The first world makes its own.
    sims:Option<Arc<dyn crate::gpu_sim::SimPrograms>>,
    /// Shared `@group(0)` bind group layout exposed to compiled `RenderPlugin`s.
    plugin_frame_layout:w::BindGroupLayout,
    /// Sort the pixels by material for geometry that draws once, without and
    /// with tile feedback. Present where the device can do that: see notes.rs.
    sorter:Option<RenderPipeline>,
    sampler:w::Sampler,shadow_filter:w::Sampler,tile:w::Sampler,
}
impl Programs{
 fn env_key(&self)->custom_pipelines::ForwardEnvKey{
    custom_pipelines::ForwardEnvKey::new(
        self.signals,
        self.forward,
        self.detail,
        self.rtt,
        self.surface.ray_queries,
        graphics::graph_materials_digest(self.graph.spec.as_ref()),
    ).with_notes(self.sorter.is_some())
 }
 #[inline(never)]
 #[allow(clippy::too_many_arguments)]
 fn new(d:&Device,format:TextureFormat,models:bool,spec:Option<&world::graphics::Graph>,custom_plan:custom_pipelines::CustomProjectPlan,signals:opaque::Demand,forward:ForwardFeatures,detail:bool,rtt:bool,wanted:Kinds,streamed:bool,look:crate::particles::ParticleLook)->Box<Self>{
    let culling=shader(d,"visibility",world::wgsl!("shaders/visibility.wgsl"),false);
    #[cfg(not(target_arch="wasm32"))]let update=crate::ray_query::probe_pipeline(d);
    #[cfg(target_arch="wasm32")]let update=cs(d,&shader(d,"probe traversal",world::wgsl!("shaders/probes.wgsl"),true),"update_probes");
    let post=shader_f16(d,"image formation",&shader_source::image_formation(),false);
    let sampler=d.create_sampler(&w::SamplerDescriptor{label:Some("linear clamp"),mag_filter:w::FilterMode::Linear,min_filter:w::FilterMode::Linear,..Default::default()});
    let shadow_filter=d.create_sampler(&w::SamplerDescriptor{label:Some("PCF comparison"),mag_filter:w::FilterMode::Linear,min_filter:w::FilterMode::Linear,compare:Some(w::CompareFunction::LessEqual),..Default::default()});
    let tile=d.create_sampler(&tile_sampler());
    let surface=SurfacePrograms::new(d,models,spec,signals,forward,detail,rtt,wanted,custom_plan.has_deferred());
    #[cfg(not(target_arch="wasm32"))]
    let sorter=crate::notes::served(d).then(||crate::notes::sorter(d));
    #[cfg(target_arch="wasm32")]
    let sorter=None;
    let env=custom_pipelines::ForwardEnvKey::new(signals,forward,detail,rtt,surface.ray_queries,graphics::graph_materials_digest(spec)).with_notes(sorter.is_some());
    let custom=custom_pipelines::CustomPipelineCache::new(d,spec,env,custom_plan);
    Box::new(Self{
       surface,custom,sorter,
       forward,signals,graph:graphics::Modules::new(d,spec),clouds:crate::clouds::CloudPrograms::new(d,wanted.has(Kind::Clouds)),blits:local_shadow::Blits::new(d),sun_tiles:crate::sun_tiles::Programs::new(d),vis:crate::visbuffer::VisPrograms::new(d),medium:cs(d,&post,"inject_medium"),medium_integrate:cs(d,&post,"integrate_medium"),
       particles:crate::particles::ParticlePrograms::new(d,look),
       select:scene_order::Stages::new(d,&culling),behind:crate::behind::Stages::new(d,&culling),update,pyramid:cs(d,&culling,"depth_mip"),reduce:cs(d,&culling,"depth_wide"),
       contact_half:cs(d,&post,"contact_half"),contact_filter:cs(d,&post,"contact_filter"),ssgi_half:cs(d,&post,"ssgi_half"),ssgi_filter:cs(d,&post,"ssgi_filter"),bloom:crate::bloom::Programs::new(d,&post),
       hist_build:cs(d,&post,"histogram_build"),hist_adapt:cs(d,&post,"histogram_adapt"),
       vel_tile:cs(d,&post,"vel_tile_max"),vel_neighbor:cs(d,&post,"vel_neighbor_max"),dof_dilate:cs(d,&post,"dof_near_dilate"),
       skin:signals.scatter.then(||crate::skin::pipeline(d)),
       glossy:signals.keep().map(|keep|crate::glossy::Programs::new(d,keep)),
       particle_overlay:raster(d,&post,"fullscreen",Some("particle_overlay"),&[HDR,TextureFormat::R8Unorm],false),
       present_aloft:raster(d,&post,"fullscreen",Some("present_aloft"),&[format,TextureFormat::R8Unorm],false),
       compose:screen(d,&post,"compose_lit",HDR),temporal:crate::temporal::Temporal::new(d,&post),spatial:screen(d,&post,"spatial_resolve",HDR),scene_mip:screen(d,&post,"scene_mip",HDR),scene_first:screen(d,&post,"scene_first",HDR),scene_level:screen(d,&post,"scene_level",HDR),rtt_blit:screen(d,&post,"rtt_blit",HDR),
       motion_blur:screen(d,&post,"motion_blur",HDR),dof_prefilter:screen(d,&post,"dof_prefilter",HDR),
       dof_bokeh:raster(d,&post,"fullscreen",Some("dof_bokeh"),&[HDR,HDR],false),
       present:screen(d,&post,"present",format),
       ground:streamed.then(||far_field::Pipelines::new(d,signals.formats(),false)),
       lit_ground:wanted.has(Kind::LitGround).then(||far_field::Pipelines::new(d,signals.formats(),true)),sims:None,
       plugin_frame_layout:crate::plugin::create_plugin_frame_bind_group_layout(d),
       sampler,shadow_filter,tile,
    })
 }
}

use crate::particles::ParticleGroups;
/// Airborne particles at render scale, kept out of the temporal history. They have no
/// motion of their own there, so the history of what is behind them would repeat them.
struct ParticleLayer{
    image:Image,
    /// Opacity that things in front of the particles hide.
    hidden:Image,
    /// How much of the particles outlines let through, held over time for steady edges.
    open:[Image;2],
    /// The last frame had no particles, so `open` is out of date and `image` shows older ones.
    idle:std::cell::Cell<bool>,
    /// This frame's particles are in `image`.
    drawn:std::cell::Cell<bool>,
    overlay:[BindGroup;2],
}
impl ParticleLayer{
 fn new(d:&Device,p:&Programs,u:&Buffer,motion:&Image,history:&[Image;2])->Self{
    let image=Image::new(d,"particle layer",motion.width,motion.height,HDR);
    let hidden=Image::new(d,"particle layer hidden",motion.width,motion.height,TextureFormat::R8Unorm);
    let open=["particle outlines A","particle outlines B"].map(|name|Image::new(d,name,history[0].width,history[0].height,TextureFormat::R8Unorm));
    let overlay=std::array::from_fn(|i|group(d,&p.particle_overlay,&[buf(0,u),tex(1,&history[i].view),tex(2,&motion.view),sample(4,&p.sampler),
        tex(5,&open[1-i].view),tex(54,&image.view),tex(55,&hidden.view)]));
    Self{image,hidden,open,idle:std::cell::Cell::new(true),drawn:Default::default(),overlay}
 }
 /// The layer, if this frame has something to draw in it.
 fn wanted(&self,wanted:bool)->Option<&Self>{
    if !wanted{self.idle.set(true);self.drawn.set(false);}
    wanted.then_some(self)
 }
 fn images(&self)->[&Image;4]{[&self.image,&self.hidden,&self.open[0],&self.open[1]]}
 /// Draw this frame's particles, once the scene is finished.
 fn draw(&self,e:&mut w::CommandEncoder,d:&Device,p:&Programs,r:&Persistent,groups:Option<&ParticleGroups>,i:usize,volumes:Option<&gas::Draw<'_>>){
    let dust=groups.filter(|_|r.fx.airborne()).and_then(|g|Some((g,p.particles.layer_pipeline(d,r.fx.look(p.detail))?)));
    if volumes.is_none()&&dust.is_none(){return}
    let clear=|view,color|Some(w::RenderPassColorAttachment{view,depth_slice:None,resolve_target:None,
        ops:w::Operations{load:w::LoadOp::Clear(color),store:w::StoreOp::Store}});
    if self.idle.take(){
        e.begin_render_pass(&w::RenderPassDescriptor{label:Some("particle outlines reset"),
            color_attachments:&[clear(&self.open[1-i].view,w::Color::TRANSPARENT)],..Default::default()});
    }
    let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{label:Some("particle layer"),
        color_attachments:&[clear(&self.image.view,w::Color::BLACK),clear(&self.hidden.view,w::Color::TRANSPARENT)],..Default::default()});
    if let Some(gas)=volumes{gas.record(&mut pass);}
    if let Some((groups,layer_pipe))=dust{
        pass.set_pipeline(layer_pipe);pass.set_bind_group(0,&groups.layer,&[]);
        r.fx.draw(&mut pass);
    }
    self.drawn.set(true);
 }
 /// Lay the particles over the resolved `history[i]`. The result replaces the other
 /// history image, which this frame has finished reading and the next one overwrites.
 fn lay(&self,e:&mut w::CommandEncoder,p:&Programs,history:&[Image;2],i:usize)->usize{
    let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{label:Some("particle overlay"),
        color_attachments:&[attach(&history[1-i].view,false),attach(&self.open[i].view,false)],..Default::default()});
    pass.set_pipeline(&p.particle_overlay);pass.set_bind_group(0,&self.overlay[i],&[]);pass.draw(0..3,0..1);
    1-i
 }
}
/// The passes that take the particle layer along instead of a full picture with the
/// particles on it, each for both history images.
struct Aloft{
    /// The last pass, with the outlines that it holds for the next frame.
    present:[BindGroup;2],
    /// The glow of the picture before.
    glow:[BindGroup;2],
}

/// Everything `Programs::new` reads, owned so that another thread can compile it.
struct Recipe{#[cfg(not(target_arch="wasm32"))]broken:bool,format:TextureFormat,models:bool,graph:Option<world::graphics::Graph>,custom:custom_pipelines::CustomProjectPlan,demand:opaque::Demand,forward:ForwardFeatures,detail:bool,rtt:bool,wanted:Kinds,
    /// Whether the world is streamed, and what its particles ask of their shader.
    streamed:bool,look:crate::particles::ParticleLook}
impl Recipe{
    fn build(&self,d:&Device)->Box<Programs>{
        #[cfg(not(target_arch="wasm32"))]
        if self.broken{cs(d,&module(d,"broken on purpose","@compute @workgroup_size(1) fn broken(){let x:u32=1.5;}".into()),"broken");}
        Programs::new(d,self.format,self.models,self.graph.as_ref(),self.custom.clone(),self.demand,self.forward,self.detail,self.rtt,self.wanted,self.streamed,self.look)
    }
}
const WATER_RECORDS_FALLBACK_BYTES:usize=4096;
struct Persistent{
    lamps:crate::lamps::Lamps,medium:medium::Grid,clouds:crate::clouds::CloudSystem,haze:crate::haze_shadow::HazeShadow,local:local_shadow::Atlas,distant:distant_shadow::Distant,
    decals:crate::decals::Decals,bends:Vec<world::BendSample>,rtt:rtt::RttAtlas,
    dome:super::dome::Dome,exposure:Buffer,
    fx:crate::particles::Effects,materials:Box<super::materials::Materials>,custom_materials:super::materials::CustomMaterials,shadow:crate::sun_pair::SunPair,uniform:Buffer,
    /// What `uniform` holds, for the passes that close a picture: see `Renderer::close`.
    closing:Buffer,
    noise:w::TextureView,transport:Transport,world:Resources,
    /// The streamed world that all of this was made for.
    stream:Option<Arc<world::levels::stream::World>>,
}
struct CustomViewmodelBindings{
    solid_coverage:Option<BindGroup>,
    coverage:[Option<BindGroup>;2],
    gbuf_model:Option<BindGroup>,
    /// For the notes, the pass over the screen that reads them, and late notes.
    noted:Option<[BindGroup;4]>,
    layer:Option<BindGroup>,
    solid:Option<[BindGroup;2]>,
    living:Option<[BindGroup;2]>,
    hair:Option<[BindGroup;2]>,
    deep:Option<[BindGroup;2]>,
    blend:Option<[BindGroup;2]>,
}
/// The scene behind the see-through pieces of a material, and whether those bring their own light.
pub(super) type CustomScenes=std::collections::BTreeMap<(u32,bool),BindGroup>;
struct CustomVisualBindings{
    shadow_opaque:[Option<BindGroup>;2],
    shadow_cutout:[Option<BindGroup>;2],
    solid_coverage:Option<BindGroup>,
    coverage:[Option<BindGroup>;2],
    gbuf_model:Option<BindGroup>,
    /// For the notes, the pass over the screen that reads them, and late notes.
    noted:Option<[BindGroup;4]>,
    layer:Option<BindGroup>,
    haze:Option<BindGroup>,
    solid:Option<[BindGroup;2]>,
    living:Option<[BindGroup;2]>,
    hair:Option<[BindGroup;2]>,
    deep:Option<[BindGroup;2]>,
    /// For pieces that take light, and for those that bring their own.
    blend:[Option<[BindGroup;2]>;2],
}
struct ViewmodelBindings{
    pub(super) uniform:Buffer,
    coverage:[BindGroup;2],solid_coverage:BindGroup,
    kinds:KindBindings,
    custom:std::collections::BTreeMap<u32,CustomViewmodelBindings>,
}
/// Bind groups belong to their pipeline, so each kind has them with it.
type KindBindings=[Option<[BindGroup;2]>;Kind::ALL.len()];
struct VisualBindings{
    shadow:[BindGroup;2],coverage:[BindGroup;2],solid_coverage:BindGroup,
    kinds:KindBindings,
    custom:std::collections::BTreeMap<u32,CustomVisualBindings>,
    pub(super) viewmodel:Option<Box<ViewmodelBindings>>,
}
struct SteadyBindings{
    medium:[BindGroup;2],medium_integrate:[BindGroup;2],simulate:Option<BindGroup>,local:Vec<local_shadow::Binding>,distant:Vec<local_shadow::Binding>,
    visuals:Option<VisualBindings>,
    fixed:[BindGroup;2],sky:BindGroup,coverage:[BindGroup;2],gi:[BindGroup;2],
    scenery:[BindGroup;2],
    plugin_frame:[BindGroup;2],
    custom_terrain:Option<(u32,[BindGroup;2])>,
}
fn material_group<'a>(d:&Device,p:&Programs,maps:&'a crate::materials::Materials,pass:&RenderPipeline,entries:&[w::BindGroupEntry<'a>])->BindGroup {
    if !p.detail&&!p.signals.feedback{return group(d,pass,entries)}
    let mut inputs=entries.to_vec();
    if p.detail{
        let [small,large]=maps.detail_views();
        inputs.extend([tex(35,small),tex(36,large)]);
    }
    if p.signals.feedback{
        // Virtual layers: page table, tile cache, layer table and filter.
        let (pages,cache)=maps.tiles.views();
        inputs.extend([buf(40,pages),tex(41,cache),buf(42,&maps.tiles.table),sample(43,&maps.tiles.sampler)]);
    }
    group(d,pass,&inputs)
}
impl Persistent{
    /// The shadow of the clouds, with the soft shadows beside it once there are any.
    pub(super) fn sky_shadow_view(&self)->&w::TextureView{self.haze.image().map_or_else(||self.clouds.shadow_view(),|a|&a.view)}
    /// Show the pictures that a bake took from the reflection volumes while its
    /// light holds, and the live ones otherwise. Returns whether that changed.
    fn follow_baked_reflections(&mut self)->bool{
        let baked=self.world.visuals.as_ref().and_then(|v|v.baked_reflections(self.transport.volumes()));
        self.transport.show_baked(baked)
    }
}
/// The baked probes of the air, for programs that read them.
fn air(d:&Device,p:&Programs,models:Option<&crate::visual::Visuals>)->Option<Buffer>{
    p.signals.baked.then(||models.and_then(|m|m.baked.as_ref()).map_or_else(||crate::baked::Baked::none(d).probes,|b|b.probes.clone()))
}
impl SteadyBindings{
 pub(super) fn viewmodel_uniform(&self)->Option<&Buffer>{
    self.visuals.as_ref().and_then(|v|v.viewmodel.as_deref()).map(|vm|&vm.uniform)
 }
 fn sky_group(d:&Device,p:&Programs,r:&Persistent)->BindGroup{
    group(d,&p.sky,&[buf(0,&r.uniform),tex(22,r.dome.background()),sample(23,&p.tile)])
 }
 fn new(d:&Device,p:&Programs,r:&Persistent,water_records:&Buffer)->Self{
    Self::for_visuals(d,p,r,&r.materials,r.world.visuals.as_ref(),water_records)
 }
 fn for_visuals(d:&Device,p:&Programs,r:&Persistent,maps:&crate::materials::Materials,models:Option<&crate::visual::Visuals>,water_records:&Buffer)->Self{
    let u=&r.uniform;
    let t=&r.transport;
    let sky_refl=r.dome.reflection_view(r.clouds.sky_coupled());
    let gi=std::array::from_fn(|_|{
        #[allow(unused_mut)]
        let mut list=vec![buf(0,u),tex(39,&r.shadow.view),sample(3,&p.shadow_filter),tex(37,&r.distant.image.view),
        buf(28,&t.lights),buf(29,&t.cluster_words),buf(6,&t.buffers[0]),buf(7,&t.buffers[1]),
        buf(13,&t.acceleration),buf(10,&t.changes),tex(22,sky_refl),sample(23,&p.tile),tex(32,&t.reflection_write),tex(33,&r.local.image.view),buf(44,&r.local.book),tex(45,&r.local.profiles.view),buf(46,&r.local.tables),tex(47,r.sky_shadow_view()),sample(34,&p.shadow_filter)];
        #[cfg(not(target_arch="wasm32"))]
        if let Some(h)=&t.hardware{list.extend(h.entries())}
        group(d,&p.update,&list)
    });
    // The programs may know baked light that this level has none of.
    let none;
    let baked=match (p.signals.baked,models.and_then(|m|m.baked.as_ref())){
        (false,_)=>None,
        (true,Some(baked))=>Some(baked),
        (true,None)=>{none=crate::baked::Baked::none(d);Some(&none)}
    };
    let forward=|_:usize,u:&Buffer,program:&RenderPipeline,vertex:Option<(u32,&Buffer)>,uses_params:bool,rq:bool,lit:bool|{
        let mut list=vec![buf(0,u),tex(39,&r.shadow.view),sample(3,&p.shadow_filter),tex(37,&r.distant.image.view),
            buf(28,&t.lights),buf(29,&t.cluster_words),buf(6,&t.buffers[0]),tex(8,&r.noise),sample(9,&p.tile),tex(10,&maps.maps[0]),tex(11,&maps.maps[1]),buf(12,&maps.settings),buf(13,&t.acceleration),tex(22,sky_refl),sample(23,&p.tile),tex(32,t.reflections()),tex(33,&r.local.image.view),buf(44,&r.local.book),tex(45,&r.local.profiles.view),buf(46,&r.local.tables),tex(47,r.sky_shadow_view()),sample(34,&p.shadow_filter)];
        if let Some((slot,v))=vertex{
            list.push(buf(slot,v));
            if slot==14{
                let m=models.unwrap();
                list.push(buf(15,&m.instances));
                list.extend([buf(26,&m.deltas),buf(60,&m.vertices)]);
            }
        }
        if uses_params{list.push(buf(16,&r.custom_materials.buffer));}
        if p.rtt{list.extend([tex(52,r.rtt.view()),sample(53,r.rtt.sampler())]);}
        if lit && let Some(baked)=baked{list.extend([buf(61,&baked.uv),tex(62,&baked.atlas)]);}
        if let Some(baked)=baked{list.push(buf(63,&baked.probes));}
        #[cfg(not(target_arch="wasm32"))]
        if rq && let Some(h)=&t.hardware{list.extend(h.entries())}
        #[cfg(target_arch="wasm32")]
        let _=rq;
        material_group(d,p,maps,program,&list)
    };
    // Tile feedback reads textured decals from the cluster words. The ID
    // diagnostic's coverage writes no feedback.
    let decals=p.signals.feedback.then(||buf(29,&t.cluster_words));
    let coverage=std::array::from_fn(|i|{
        let mut bindings=vec![buf(0,u),sample(9,&p.tile),tex(10,&maps.maps[0]),buf(12,&maps.settings)];
        if i==0{bindings.extend(decals.clone())}
        material_group(d,p,maps,&p.coverage[i],&bindings)
    });
    let visuals=p.visuals.as_ref().zip(models).map(|(programs,models)|{
        let visibility=|uniform:&Buffer,pass:&RenderPipeline,feedback:bool,mask_orm:bool,uses_params:bool|{
            let mut list=vec![buf(0,uniform),sample(9,&p.tile),tex(10,&maps.maps[0]),buf(12,&maps.settings),buf(14,&models.joints),buf(15,&models.instances),buf(26,&models.deltas),buf(60,&models.vertices)];
            if feedback{list.extend(decals.clone())}
            if mask_orm{list.push(tex(11,&maps.maps[1]));}
            if uses_params{list.push(buf(16,&r.custom_materials.buffer));}
            material_group(d,p,maps,pass,&list)
        };
        let make_solid_coverage=|uniform:&Buffer,pass:&RenderPipeline,uses_params:bool|{
            let mut list=vec![buf(0,uniform),buf(14,&models.joints),buf(15,&models.instances),buf(26,&models.deltas),buf(60,&models.vertices)];
            if p.signals.feedback{list.extend([buf(29,&t.cluster_words),buf(42,&maps.tiles.table)]);}
            if uses_params{list.push(buf(16,&r.custom_materials.buffer));}
            group(d,pass,&list)
        };
        let make_shadow_opaque=|uniform:&Buffer,pass:&RenderPipeline,uses_params:bool|{
            let mut list=vec![buf(0,uniform),buf(14,&models.joints),buf(15,&models.instances),buf(26,&models.deltas),buf(60,&models.vertices)];
            if uses_params{list.push(buf(16,&r.custom_materials.buffer));}
            group(d,pass,&list)
        };
        let surfaces=|uniform:&Buffer,drawn:&[Kind]|->KindBindings{
            Kind::ALL.map(|kind|p.kind(kind).filter(|_|drawn.contains(&kind))
                .map(|program|std::array::from_fn(|i|forward(i,uniform,program,Some((14,&models.joints)),false,p.surface.ray_queries,matches!(kind,Kind::Solid|Kind::Deep|Kind::Living|Kind::Hair|Kind::Coat)))))
        };
        let make_custom_gbuf=|uniform:&Buffer,pass:&RenderPipeline,uses_params:bool|{
            let mut list=vec![
                buf(0,uniform),tex(8,&r.noise),sample(9,&p.tile),
                tex(10,&maps.maps[0]),tex(11,&maps.maps[1]),buf(12,&maps.settings),
                buf(14,&models.joints),buf(15,&models.instances),buf(26,&models.deltas),buf(60,&models.vertices),
                buf(29,&t.cluster_words),
            ];
            if uses_params{list.push(buf(16,&r.custom_materials.buffer));}
            material_group(d,p,maps,pass,&list)
        };
        let viewmodel=models.has_any_viewmodel().then(||{
            let vm_u=empty(d,"viewmodel view",w::BufferUsages::UNIFORM|w::BufferUsages::COPY_DST,std::mem::size_of::<Frame>());
            let coverage=std::array::from_fn(|i|visibility(&vm_u,&programs.coverage[i],i==0,false,false));
            let solid_coverage=make_solid_coverage(&vm_u,&programs.solid_coverage,false);
            let kinds=surfaces(&vm_u,&[Kind::Solid,Kind::Deep,Kind::Living,Kind::Hair,Kind::Coat,Kind::ViewmodelBlend]);
            let mut custom=std::collections::BTreeMap::new();
            for (master_id,active) in p.custom.active_iter(){
                let mp=&active.programs;
                let bu=mp.bindings;
                let fwd_params=bu.surface_uses_params||bu.vertex_uses_params;
                let cov_params=bu.vertex_uses_params||bu.mask_uses_params;
                let rq=mp.ray_queries();
                custom.insert(master_id,CustomViewmodelBindings{
                    solid_coverage:mp.solid_coverage().map(|pipe|make_solid_coverage(&vm_u,pipe,bu.vertex_uses_params)),
                    coverage:std::array::from_fn(|i|mp.coverage(i).map(|pipe|visibility(&vm_u,pipe,i==0,bu.mask_uses_orm,cov_params))),
                    gbuf_model:mp.gbuf_model().map(|pipe|make_custom_gbuf(&vm_u,pipe,fwd_params)),
                    noted:None,
                    layer:None,
                    solid:mp.solid().map(|pipe|std::array::from_fn(|i|forward(i,&vm_u,pipe,Some((14,&models.joints)),fwd_params,rq,true))),
                    living:mp.living().map(|pipe|std::array::from_fn(|i|forward(i,&vm_u,pipe,Some((14,&models.joints)),fwd_params,rq,true))),
                    hair:mp.hair().map(|pipe|std::array::from_fn(|i|forward(i,&vm_u,pipe,Some((14,&models.joints)),fwd_params,rq,true))),
                    deep:mp.deep().map(|pipe|std::array::from_fn(|i|forward(i,&vm_u,pipe,Some((14,&models.joints)),fwd_params,rq,true))),
                    blend:mp.viewmodel_blend().map(|pipe|std::array::from_fn(|i|forward(i,&vm_u,pipe,Some((14,&models.joints)),fwd_params,rq,false))),
                });
            }
            Box::new(ViewmodelBindings{uniform:vm_u,coverage,solid_coverage,kinds,custom})
        });
        let mut custom=std::collections::BTreeMap::new();
        for (master_id,active) in p.custom.active_iter(){
            let mp=&active.programs;
            let bu=mp.bindings;
            let fwd_params=bu.surface_uses_params||bu.vertex_uses_params;
            let cov_params=bu.vertex_uses_params||bu.mask_uses_params;
            let rq=mp.ray_queries();
            custom.insert(master_id,CustomVisualBindings{
                shadow_opaque:std::array::from_fn(|i|mp.shadow_opaque(i).map(|pipe|make_shadow_opaque(u,pipe,bu.vertex_uses_params))),
                shadow_cutout:std::array::from_fn(|i|mp.shadow_cutout(i).map(|pipe|visibility(u,pipe,false,bu.mask_uses_orm,cov_params))),
                solid_coverage:mp.solid_coverage().map(|pipe|make_solid_coverage(u,pipe,bu.vertex_uses_params)),
                coverage:std::array::from_fn(|i|mp.coverage(i).map(|pipe|visibility(u,pipe,i==0,bu.mask_uses_orm,cov_params))),
                gbuf_model:mp.gbuf_model().map(|pipe|make_custom_gbuf(u,pipe,fwd_params)),
                #[cfg(not(target_arch="wasm32"))]
                noted:mp.noted().map(|n|[make_shadow_opaque(u,&n.note[0],bu.vertex_uses_params),make_custom_gbuf(u,&n.fill[0],fwd_params),make_custom_gbuf(u,&n.fill[1],fwd_params),make_shadow_opaque(u,&n.note[1],bu.vertex_uses_params)]),
                #[cfg(target_arch="wasm32")]
                noted:None,
                layer:mp.layer().map(|pipe|make_custom_gbuf(u,pipe,fwd_params)),
                haze:mp.haze().map(|pipe|visibility(u,pipe,false,bu.mask_uses_orm,cov_params)),
                solid:mp.solid().map(|pipe|std::array::from_fn(|i|forward(i,u,pipe,Some((14,&models.joints)),fwd_params,rq,true))),
                living:mp.living().map(|pipe|std::array::from_fn(|i|forward(i,u,pipe,Some((14,&models.joints)),fwd_params,rq,true))),
                hair:mp.hair().map(|pipe|std::array::from_fn(|i|forward(i,u,pipe,Some((14,&models.joints)),fwd_params,rq,true))),
                deep:mp.deep().map(|pipe|std::array::from_fn(|i|forward(i,u,pipe,Some((14,&models.joints)),fwd_params,rq,true))),
                blend:[false,true].map(|unlit|mp.blend(unlit).map(|pipe|std::array::from_fn(|i|forward(i,u,pipe,Some((14,&models.joints)),fwd_params,rq,false)))),
            });
        }
        VisualBindings{
            shadow:std::array::from_fn(|i|visibility(u,&programs.shadow[i],false,false,false)),
            coverage:std::array::from_fn(|i|visibility(u,&programs.coverage[i],i==0,false,false)),
            solid_coverage:make_solid_coverage(u,&programs.solid_coverage,false),
            kinds:surfaces(u,&[Kind::Solid,Kind::Deep,Kind::Living,Kind::Hair,Kind::Coat,Kind::Sheer,Kind::Blend]),
            custom,
            viewmodel,
        }
    });
    let custom_terrain={
        let tid=r.custom_materials.terrain_master_id;
        if tid!=0{
            p.custom.get(tid).and_then(|active|{
                let pipe=active.programs.terrain_scenery()?;
                let uses_params=active.programs.bindings.surface_uses_params;
                let rq=active.programs.ray_queries();
                Some((tid,std::array::from_fn(|i|forward(i,u,pipe,None,uses_params,rq,false))))
            })
        }else{None}
    };
    let simulate=r.fx.create_simulate_bindings(d,&p.particles,u,water_records);
    let plugin_frame=std::array::from_fn(|_|{
        d.create_bind_group(&w::BindGroupDescriptor{
            label:Some("plugin frame"),
            layout:&p.plugin_frame_layout,
            entries:&[
                buf(0,u),
                sample(3,&p.shadow_filter),
                buf(6,&t.buffers[0]),
                buf(13,&t.acceleration),
                tex(22,sky_refl),
                sample(23,&p.tile),
                buf(28,&t.lights),
                buf(29,&t.cluster_words),
                tex(33,&r.local.image.view),
                sample(34,&p.shadow_filter),
                tex(37,&r.distant.image.view),
                tex(39,&r.shadow.view),
                buf(44,&r.local.book),
                tex(45,&r.local.profiles.view),
                buf(46,&r.local.tables),
                tex(47,r.sky_shadow_view()),
            ],
        })
    });
    Self{local:r.local.bind(d,p,r,maps,models),distant:r.distant.bind(d,p,r,maps,models),
         medium:r.medium.bind_inject(d,&p.medium,u,t,&r.shadow,&r.local,r.sky_shadow_view(),&p.shadow_filter,&p.sampler,&p.tile),
         medium_integrate:r.medium.bind_integrate(d,&p.medium_integrate,u),
         simulate,visuals,gi,coverage,sky:Self::sky_group(d,p,r),
         fixed:std::array::from_fn(|i|material_group(d,p,maps,&p.fixed[i],&[buf(0,u),sample(9,&p.tile),tex(10,&maps.maps[0]),buf(12,&maps.settings)])),
         scenery:std::array::from_fn(|i|forward(i,u,&p.scenery,None,false,p.surface.ray_queries,false)),
         plugin_frame,
         custom_terrain}
 }
}
// The optional lens passes need full-size scratch only on first use.
// Rebind the output groups that read them without resetting histories,
// scene resources or auto exposure. Keep them warm until the next resize.
struct PostTargets{
    blur:Image,
    vel_tile:Image,vel_max:Image,dof_coc:Image,dof_near_tile:Image,dof_near:Image,dof_far:Image,
    vel_tile_bg:[BindGroup;2],vel_neighbor_bg:BindGroup,mb_bg:[BindGroup;2],
    dof_pre_bg:[BindGroup;3],dof_dilate_bg:BindGroup,dof_bokeh_bg:BindGroup,
    filter:[BindGroup;3],hist:[BindGroup;3],adapt:BindGroup,out:[BindGroup;3],debug:BindGroup,
}
impl PostTargets{
 #[allow(clippy::too_many_arguments)]
 fn new(d:&Device,p:&Programs,u:&Buffer,exposure:&Buffer,color:&Image,motion:&Image,
        history:&[Image;2],bloom:&crate::bloom::Pyramid,lens:bool)->Self{
    let (full_w,full_h)=(history[0].width,history[0].height);
    let (w0,h0)=(bloom.half.width,bloom.half.height);
    let (lens_w,lens_h)=if lens{(full_w,full_h)}else{(1,1)};
    let blur=Image::new(d,"motion blur hdr",lens_w,lens_h,HDR);
    let tw=lens_w.div_ceil(16).max(1);let th=lens_h.div_ceil(16).max(1);
    let vel_tile=Image::storage(d,"velocity tile max",tw,th,HDR);
    let vel_max=Image::storage(d,"velocity neighbor max",tw,th,HDR);
    let (dw,dh)=if lens{(w0,h0)}else{(1,1)};
    let dof_coc=Image::new(d,"dof prefilter coc",dw,dh,HDR);
    let dof_near_tile=Image::new(d,"dof near tile",dw.div_ceil(8).max(1),dh.div_ceil(8).max(1),TextureFormat::R32Float);
    let dof_near=Image::new(d,"dof near bokeh",dw,dh,HDR);
    let dof_far=Image::new(d,"dof far bokeh",dw,dh,HDR);
    let vel_tile_bg=std::array::from_fn(|i|group(d,&p.vel_tile,&[buf(0,u),tex(1,&history[i].view),tex(2,&motion.view),tex(35,&vel_tile.view)]));
    let vel_neighbor_bg=group(d,&p.vel_neighbor,&[tex(35,&vel_max.view),tex(18,&vel_tile.view)]);
    let mb_bg=std::array::from_fn(|i|group(d,&p.motion_blur,&[buf(0,u),tex(1,&history[i].view),tex(2,&motion.view),sample(4,&p.sampler),tex(18,&vel_max.view)]));
    let post_sources=[&history[0],&history[1],&blur];
    let dof_pre_bg=std::array::from_fn(|i|group(d,&p.dof_prefilter,&[buf(0,u),tex(1,&post_sources[i].view),sample(4,&p.sampler)]));
    let dof_dilate_bg=group(d,&p.dof_dilate,&[tex(1,&dof_coc.view),tex(21,&dof_near_tile.view)]);
    let dof_bokeh_bg=group(d,&p.dof_bokeh,&[buf(0,u),tex(1,&dof_coc.view),sample(4,&p.sampler),tex(24,&dof_near_tile.view)]);
    let filter=std::array::from_fn(|i|group(d,&p.bloom.prefilter,&[buf(0,u),tex(1,&post_sources[i].view),sample(4,&p.sampler)]));
    let hist=std::array::from_fn(|i|group(d,&p.hist_build,&[tex(1,&post_sources[i].view),buf(14,exposure)]));
    let adapt=group(d,&p.hist_adapt,&[buf(0,u),buf(14,exposure)]);
    let output=|image:&Image|group(d,&p.present,&[buf(0,u),tex(1,&image.view),sample(4,&p.sampler),tex(6,&bloom.half.view),tex(10,&bloom.quarter.view),buf(15,exposure),tex(19,&dof_near.view),tex(20,&dof_far.view)]);
    let out=std::array::from_fn(|i|output(post_sources[i]));
    let debug=output(color);
    Self{blur,vel_tile,vel_max,dof_coc,dof_near_tile,dof_near,dof_far,vel_tile_bg,vel_neighbor_bg,mb_bg,dof_pre_bg,dof_dilate_bg,dof_bokeh_bg,filter,hist,adapt,out,debug}
 }
}
impl Frame{
 fn motion_blur(&self)->bool{self.motion_ctrl.x>0.001&&self.motion_ctrl.y>=0.5}
 fn uses_lens(&self)->bool{self.motion_blur()||self.optics.x>0.}
}
struct Targets{
    signals:opaque::Maps,
    custom:graphics::Scratch,
    clouds:crate::clouds::CloudTargets,
    /// Copy of the opaque scene that glass refracts, and the transparent
    /// pipelines' second group: that copy with the scene depth, or without
    /// for held equipment.
    scene:Image,refract:opaque::Scenes,viewmodel_refract:Option<BindGroup>,
    custom_refract:CustomScenes,
    /// What transparent surfaces hide of each pixel and at which distance.
    /// One texel until some are in view.
    veil:Image,
    /// The last frame left something in `veil`.
    veiled:std::cell::Cell<bool>,
    custom_viewmodel_refract:std::collections::BTreeMap<u32,BindGroup>,
    pub(super) custom_generation:u64,
    /// Dedicated Reverse-Z depth target for first-person viewmodels, allocated
    /// lazily on views that actually draw viewmodels (zero bytes when unused).
    viewmodel_depth:Option<Image>,
    /// For each blurred level of `scene`: its view and the group that reads the level above.
    scene_levels:Vec<(w::TextureView,BindGroup)>,
    color:Image,motion:Image,depth:Image,hiz:Image,wide:Image,reduce:BindGroup,air_behind:[BindGroup;2],contact:Image,contact_trace:Image,indirect_fallback:Option<Image>,ssgi_trace:Image,ssgi:Image,water:Image,history:[Image;2],post:PostTargets,
    bloom:crate::bloom::Pyramid,
    select:scene_order::Selection,pyramid:BindGroup,contact_pass:BindGroup,contact_filter:BindGroup,ssgi_pass:[BindGroup;2],ssgi_filter:BindGroup,
    compose:[BindGroup;2],compose_indirect:BindGroup,dust:Option<ParticleGroups>,
    /// Allocated for the first frame with airborne particles and temporal filtering.
    particles:Option<ParticleLayer>,aloft:Option<Aloft>,
    /// The glow of the picture before, had it no particles.
    glow:[BindGroup;2],
    /// Which history image the last frame went on to display.
    shown:std::cell::Cell<usize>,
    /// Only the display got the particles of the last frame, and that image has none.
    bare:std::cell::Cell<bool>,
    taa:[BindGroup;2],spatial:BindGroup,
    /// The skin filter's inputs: light on skin and scene depth.
    skin:Option<BindGroup>,
    /// Half-resolution reflections, made for the first live frame.
    glossy:Option<crate::glossy::Targets>,
    /// Lazy Visibility Buffer targets for compute-rasterized small clusters.
    vis:Option<crate::visbuffer::VisTargets>,
    /// Lazy thin G-buffer targets (`2 × Rgba32Uint` = 32 B/sample) for deferred
    /// custom Master Materials (never aliased with `vis`).
    pub(super) custom_gbuf:Option<crate::custom_gbuf::CustomGbufTargets>,
    /// While geometry draws once: which triangle each pixel shows.
    #[cfg(not(target_arch="wasm32"))]
    pub(super) notes:Option<crate::notes::View>,
}
impl Targets{
 /// The composition pass reads one frame's targets and one world's steady
 /// resources. Resizing replaces the former, a level change the latter.
 #[allow(clippy::too_many_arguments)]
 pub(super) fn compose_groups(d:&Device,p:&Programs,r:&Persistent,color:&Image,motion:&Image,depth:&Image,contact:&Image,clouds:&crate::clouds::CloudTargets)->[BindGroup;2]{
    let u=&r.closing;
    let sky_refl=r.dome.reflection_view(r.clouds.sky_coupled());
    std::array::from_fn(|i|group(d,&p.compose,&[
        buf(0,u),tex(1,&color.view),tex(2,&motion.view),tex(3,&depth.view),sample(4,&p.sampler),tex(7,&contact.view),
        tex(8,&r.shadow.view),buf(26,&r.transport.buffers[0]),tex(22,sky_refl),sample(23,&p.tile),
        buf(28,&r.transport.lights),buf(29,&r.transport.cluster_words),
        buf(13,&r.transport.acceleration),tex(31,&r.medium.view),tex(33,&r.local.image.view),buf(44,&r.local.book),tex(45,&r.local.profiles.view),buf(46,&r.local.tables),tex(47,r.sky_shadow_view()),tex(48,clouds.hist_view(i)),tex(49,clouds.meta_view(i)),sample(34,&p.shadow_filter)
    ]))
 }
 pub(super) fn dust_group(d:&Device,p:&Programs,r:&Persistent,uniform:&Buffer,depth:&Image,water:&Image,veil:&Image)->Option<ParticleGroups>{
    let ctx=crate::particles::DustBindCtx{
        uniform,
        noise:&r.noise,
        tile_sampler:&p.tile,
        sky_refl:r.dome.reflection_view(r.clouds.sky_coupled()),
        acceleration:&r.transport.acceleration,
        lights:&r.transport.lights,
        cluster_words:&r.transport.cluster_words,
        local_shadow:&r.local.image.view,
        shadow_filter:&p.shadow_filter,
        local_book:&r.local.book,
        local_profiles:&r.local.profiles.view,
        local_tables:&r.local.tables,
        depth:&depth.view,
        water:&water.view,
        veil:&veil.view,
        surfaces:crate::particles::SurfaceMaps{
            maps:[&r.materials.maps[0],&r.materials.maps[1]],
            layers:&r.materials.settings,
            detail:p.detail.then(||r.materials.detail_views()),
        },
    };
    r.fx.create_dust_groups(d,&p.particles,&ctx)
 }
 /// What a glossy ray lights its hits with.
 fn glossy_scene<'a>(p:&'a Programs,r:&'a Persistent,uniform:&'a Buffer)->Vec<w::BindGroupEntry<'a>>{
    let t=&r.transport;
    #[allow(unused_mut)]
    let mut list=vec![buf(0,uniform),sample(3,&p.shadow_filter),buf(6,&t.buffers[0]),buf(13,&t.acceleration),
        tex(22,r.dome.reflection_view(r.clouds.sky_coupled())),sample(23,&p.tile),
        buf(28,&t.lights),buf(29,&t.cluster_words),tex(33,&r.local.image.view),sample(34,&p.shadow_filter),tex(37,&r.distant.image.view),
        tex(39,&r.shadow.view),buf(44,&r.local.book),tex(45,&r.local.profiles.view),buf(46,&r.local.tables),tex(47,r.sky_shadow_view())];
    #[cfg(not(target_arch="wasm32"))]
    if p.glossy.as_ref().is_some_and(|g|g.ray_queries) && let Some(h)=&t.hardware{list.extend(h.entries())}
    list
 }
 /// The targets of the glossy reflection pass, which a film and a compact
 /// picture never ask for. Returns whether the pass can run.
 pub(super) fn ensure_glossy(&mut self,d:&Device,p:&Programs,r:&Persistent)->bool{
    let s=&self.signals;
    let (Some(programs),Some(notes),Some(separated))=(&p.glossy,s.notes(),s.separated())else{return false};
    if self.glossy.is_none(){
        let inputs=crate::glossy::Inputs{uniform:&r.uniform,depth:&self.depth.view,color:&self.color.view,motion:&self.motion.view,notes:&notes.view,separated:&separated.view};
        self.glossy=Some(crate::glossy::Targets::new(d,programs,[self.color.width,self.color.height],&inputs,&Self::glossy_scene(p,r,&r.uniform)));
    }
    true
 }
 /// Lets held equipment use the reflection pass, once `ensure_glossy` and
 /// `ensure_viewmodel` have run. Returns whether it can.
 pub(super) fn hold_glossy(&mut self,d:&Device,p:&Programs,r:&Persistent,uniform:&Buffer)->bool{
    let s=&self.signals;
    let (Some(targets),Some(programs),Some(depth))=(&mut self.glossy,&p.glossy,&self.viewmodel_depth)else{return false};
    let (Some(notes),Some(separated))=(s.notes(),s.separated())else{return false};
    let inputs=crate::glossy::Inputs{uniform,depth:&depth.view,color:&self.color.view,motion:&self.motion.view,notes:&notes.view,separated:&separated.view};
    targets.hold(d,programs,&inputs,&Self::glossy_scene(p,r,uniform));
    true
 }
 pub(super) fn vis_resolve_groups(d:&Device,p:&Programs,r:&Persistent,gbuf0:&Image,gbuf1:&Image)->Option<[BindGroup;2]>{
    let (program,models)=p.kind(Kind::Resolve).zip(r.world.visuals.as_ref())?;
    let u=&r.uniform;
    let t=&r.transport;
    let maps=&r.materials;
    let sky_refl=r.dome.reflection_view(r.clouds.sky_coupled());
    Some(std::array::from_fn(|_|{
        let mut list=vec![buf(0,u),tex(39,&r.shadow.view),sample(3,&p.shadow_filter),tex(37,&r.distant.image.view),
            buf(28,&t.lights),buf(29,&t.cluster_words),buf(6,&t.buffers[0]),tex(8,&r.noise),sample(9,&p.tile),
            tex(10,&maps.maps[0]),tex(11,&maps.maps[1]),buf(12,&maps.settings),buf(13,&t.acceleration),
            buf(15,&models.instances),tex(22,sky_refl),sample(23,&p.tile),tex(32,t.reflections()),
            tex(33,&r.local.image.view),buf(44,&r.local.book),tex(45,&r.local.profiles.view),buf(46,&r.local.tables),
            tex(47,r.sky_shadow_view()),sample(34,&p.shadow_filter),tex(50,&gbuf0.view),tex(51,&gbuf1.view)];
        if p.rtt{list.extend([tex(52,r.rtt.view()),sample(53,r.rtt.sampler())]);}
        let air=air(d,p,Some(models));
        list.extend(air.as_ref().map(|b|buf(63,b)));
        #[cfg(not(target_arch="wasm32"))]
        if p.surface.ray_queries && let Some(h)=&t.hardware{list.extend(h.entries())}
        material_group(d,p,maps,program,&list)
    }))
 }
 fn custom_resolve_groups_with(d:&Device,p:&Programs,r:&Persistent,u:&Buffer,gbuf0:&w::TextureView,gbuf1:&w::TextureView,layers:&crate::custom_gbuf::SurfaceLayers,told:&crate::custom_gbuf::ToldLight)->Vec<crate::custom_gbuf::ResolveGroups>{
    let t=&r.transport;
    let sky_refl=r.dome.reflection_view(r.clouds.sky_coupled());
    let (pipe,light)=p.surface.custom_resolve(d);
    let air=air(d,p,r.world.visuals.as_ref());
    let groups={
        #[allow(unused_mut)]
        let mut list=vec![
            buf(0,u),sample(3,&p.shadow_filter),buf(6,&t.buffers[0]),buf(13,&t.acceleration),
            tex(22,sky_refl),sample(23,&p.tile),buf(28,&t.lights),buf(29,&t.cluster_words),
            tex(32,t.reflections()),tex(33,&r.local.image.view),sample(34,&p.shadow_filter),
            tex(37,&r.distant.image.view),tex(39,&r.shadow.view),buf(44,&r.local.book),
            tex(45,&r.local.profiles.view),buf(46,&r.local.tables),tex(47,r.sky_shadow_view()),
            tex(50,gbuf0),tex(51,gbuf1),tex(54,&layers.view),tex(55,&layers.glow),
            tex(56,&told.shade),tex(57,&told.words),
        ];
        list.extend(air.as_ref().map(|b|buf(63,b)));
        #[cfg(not(target_arch="wasm32"))]
        if p.surface.ray_queries && let Some(h)=&t.hardware{list.extend(h.entries())}
        let resolve=group(d,pipe,&list);
        // The passes before it read less. The lamps read words that come before their own.
        for entry in &mut list{if entry.binding==57{*entry=tex(57,&told.before_lamps)}}
        crate::custom_gbuf::ResolveGroups{resolve,light:std::array::from_fn(|i|{
            let read=crate::custom_gbuf::LIGHT_READS[i];
            let own:Vec<_>=list.iter().filter(|e|read.contains(&e.binding)).cloned().collect();
            group(d,&light[i],&own)
        })}
    };
    vec![groups.clone(),groups]
 }
 pub(super) fn custom_resolve_groups(d:&Device,p:&Programs,r:&Persistent,gbuf0:&w::TextureView,gbuf1:&w::TextureView,layers:&crate::custom_gbuf::SurfaceLayers,told:&crate::custom_gbuf::ToldLight)->Vec<crate::custom_gbuf::ResolveGroups>{
    Self::custom_resolve_groups_with(d,p,r,&r.uniform,gbuf0,gbuf1,layers,told)
 }
 pub(super) fn ensure_custom_gbuf(&mut self,d:&Device,p:&Programs,r:&Persistent,vm_uniform:Option<&Buffer>){
    let size=(self.color.width,self.color.height);
    let layered=r.world.visuals.as_ref().is_some_and(|m|!m.surface_layer_draws().is_empty());
    if let Some(cg)=&mut self.custom_gbuf && cg.serves(size,layered){
        if vm_uniform.is_some() && cg.vm_resolve_groups.is_empty(){
            cg.rebuild_vm_resolve_groups(|g0,g1,over,told|vm_uniform.map(|u|Self::custom_resolve_groups_with(d,p,r,u,g0,g1,over,told)).unwrap_or_default());
        }
        return;
    }
    self.custom_gbuf=Some(crate::custom_gbuf::CustomGbufTargets::new(
        d,size.0,size.1,layered,
        |g0,g1,over,told|Self::custom_resolve_groups(d,p,r,g0,g1,over,told),
        |g0,g1,over,told|vm_uniform.map(|u|Self::custom_resolve_groups_with(d,p,r,u,g0,g1,over,told)).unwrap_or_default(),
    ));
 }
 fn note_bytes(&self)->usize{
    #[cfg(not(target_arch="wasm32"))]
    return self.notes.as_ref().map_or(0,|n|n.bytes);
    #[cfg(target_arch="wasm32")]
    0
 }
 /// Everything a view needs to read notes this frame.
 #[cfg(not(target_arch="wasm32"))]
 pub(super) fn ensure_notes(&mut self,d:&Device,p:&Programs,r:&Persistent){
    let (Some(models),Some(sorter))=(r.world.visuals.as_ref(),p.sorter.as_ref())else{return};
    let Some(starts)=&models.note_starts else{return};
    let masters=models.custom_gbuf_ranges().iter().filter_map(|range|Some((range.master,p.custom.get(range.master)?.programs.noted()?)));
    let cut=models.cuts.as_ref().map(|c|(&c.compacted,&c.commands));
    crate::notes::View::fit(&mut self.notes,d,(self.color.width,self.color.height),&self.depth.view,sorter,
        [starts,&models.indices],cut,p.custom.generation(),masters);
 }
 pub(super) fn ensure_visbuffer(&mut self,d:&Device,p:&Programs,r:&Persistent){
    let Some(models)=r.world.visuals.as_ref().filter(|m|m.vis_supported)else{return};
    let Some(cuts)=models.cuts.as_ref()else{return};
    if self.vis.as_ref().is_some_and(|v|v.width==self.color.width&&v.height==self.color.height){return}
    if p.kind(Kind::Resolve).is_none(){return}
    self.vis=Some(crate::visbuffer::VisTargets::new(
        d,&p.vis,&r.uniform,&cuts.sw_queue,models,self.color.width,self.color.height,
        |g0,g1|Self::vis_resolve_groups(d,p,r,g0,g1).expect("vis_resolve pipeline"),
    ));
 }
 pub(super) fn rebind_steady(&mut self,d:&Device,p:&Programs,r:&Persistent,vm_uniform:Option<&Buffer>){
    self.clouds.rebind(d,&p.clouds,&r.clouds,&r.dome,&r.closing,&p.sampler,&p.tile,self.color.width,self.color.height,&self.depth);
    self.compose=Self::compose_groups(d,p,r,&self.color,&self.motion,&self.depth,&self.contact,&self.clouds);
    let indirect_view=&self.signals.indirect.as_ref().or(self.indirect_fallback.as_ref()).expect("indirect gbuf or fallback").view;
    self.compose_indirect=Self::compose_indirect_group(d,p,indirect_view,&self.ssgi,&self.veil);
    self.ssgi_pass=Self::ssgi_groups(d,p,&r.closing,&self.color,&self.motion,&self.depth,&self.history,indirect_view,&self.ssgi_trace,&self.ssgi);
    self.ssgi_filter=group(d,&p.ssgi_filter,&[buf(0,&r.closing),tex(3,&self.depth.view),tex(50,&self.ssgi_trace.view),tex(51,&self.ssgi.view)]);
    if let (Some(targets),Some(programs))=(&mut self.glossy,&p.glossy){targets.rebind(d,programs,&Self::glossy_scene(p,r,&r.uniform));}
    self.dust=Self::dust_group(d,p,r,&r.closing,&self.depth,&self.water,&self.veil);
    (self.refract,self.viewmodel_refract)=Self::refract_groups(d,p,&self.scene,&self.depth);
    (self.custom_refract,self.custom_viewmodel_refract)=Self::custom_refract_groups(d,p,&self.scene,&self.depth);
    self.custom_generation=p.custom.generation();
    self.rebind_models(d,p,r,vm_uniform);
 }
 /// The software rasterizer's bindings read the model buffers directly.
 pub(super) fn rebind_models(&mut self,d:&Device,p:&Programs,r:&Persistent,vm_uniform:Option<&Buffer>){
    if let Some(vis)=&mut self.vis{
        if let Some((models,cuts))=r.world.visuals.as_ref().filter(|m|m.vis_supported).and_then(|m|m.cuts.as_ref().map(|c|(m,c)))
            && let Some(resolve_bg)=Self::vis_resolve_groups(d,p,r,&vis.gbuf0,&vis.gbuf1)
        {
            vis.rebind(d,&p.vis,&r.uniform,&cuts.sw_queue,models,resolve_bg);
        }else{
            self.vis=None;
        }
    }
    if let Some(cg)=&mut self.custom_gbuf{
        cg.rebuild_resolve_groups(
            |g0,g1,over,told|Self::custom_resolve_groups(d,p,r,g0,g1,over,told),
            |g0,g1,over,told|vm_uniform.map(|u|Self::custom_resolve_groups_with(d,p,r,u,g0,g1,over,told)).unwrap_or_default(),
        );
    }
 }
 fn compose_indirect_group(d:&Device,p:&Programs,indirect_view:&w::TextureView,ssgi:&Image,veil:&Image)->BindGroup{
    d.create_bind_group(&w::BindGroupDescriptor{
        label:Some("compose indirect, ssgi and veil"),
        layout:&p.compose.get_bind_group_layout(1),
        entries:&[tex(0,indirect_view),tex(1,&ssgi.view),tex(2,&veil.view)],
    })
 }
 #[allow(clippy::too_many_arguments)]
 fn ssgi_groups(d:&Device,p:&Programs,u:&Buffer,color:&Image,motion:&Image,depth:&Image,history:&[Image;2],indirect_view:&w::TextureView,ssgi_trace:&Image,ssgi:&Image)->[BindGroup;2]{
    std::array::from_fn(|i|group(d,&p.ssgi_half,&[
        buf(0,u),tex(1,&color.view),tex(2,&motion.view),tex(3,&depth.view),
        sample(4,&p.sampler),tex(5,&history[1-i].view),tex(50,&ssgi.view),tex(51,&ssgi_trace.view),tex(52,indirect_view)
    ]))
 }
 /// The transparent pipelines' second group: the copy of the opaque scene
 /// with scene depth, or without for held equipment. The group belongs to
 /// its pipeline, so a rebuilt pipeline needs it made again.
 fn refract_groups(d:&Device,p:&Programs,scene:&Image,depth:&Image)->(opaque::Scenes,Option<BindGroup>){
    let (world,held)=([p.kind(Kind::Sheer),p.kind(Kind::Blend)],p.kind(Kind::ViewmodelBlend));
    if world.iter().flatten().next().or(held.as_ref()).is_none(){return Default::default()}
    // Rough glass reads between levels.
    let smooth=d.create_sampler(&w::SamplerDescriptor{label:Some("refraction scene"),mag_filter:w::FilterMode::Linear,min_filter:w::FilterMode::Linear,mipmap_filter:w::MipmapFilterMode::Linear,..Default::default()});
    // Held equipment has a depth target of its own and does not meet the scene.
    let blank=Image::new(d,"no refraction depth",1,1,DEPTH);
    let make=|label:&str,program:&RenderPipeline,z:&Image|d.create_bind_group(&w::BindGroupDescriptor{label:Some(label),layout:&program.get_bind_group_layout(1),
        entries:&[tex(0,&scene.view),tex(1,&z.view),sample(2,&smooth)]});
    (world.map(|program|program.map(|program|make("refraction scene",program,depth))),
        held.map(|program|make("viewmodel transparent scene",program,&blank)))
 }
 pub(super) fn custom_refract_groups(d:&Device,p:&Programs,scene:&Image,depth:&Image)->(CustomScenes,std::collections::BTreeMap<u32,BindGroup>){
    if p.custom.is_empty(){return Default::default()}
    let mut world_map=std::collections::BTreeMap::new();
    let mut vm_map=std::collections::BTreeMap::new();
    let smooth=d.create_sampler(&w::SamplerDescriptor{label:Some("custom refraction scene"),mag_filter:w::FilterMode::Linear,min_filter:w::FilterMode::Linear,mipmap_filter:w::MipmapFilterMode::Linear,..Default::default()});
    let blank=Image::new(d,"custom no refraction depth",1,1,DEPTH);
    let make=|layout:&w::BindGroupLayout,z:&Image|d.create_bind_group(&w::BindGroupDescriptor{
        label:Some("custom refraction scene"),
        layout,
        entries:&[tex(0,&scene.view),tex(1,&z.view),sample(2,&smooth)],
    });
    for (master_id,active) in p.custom.active_iter(){
        for unlit in [false,true]{
            if let Some(pipe)=active.programs.blend(unlit){
                let layout=pipe.get_bind_group_layout(1);
                world_map.insert((master_id,unlit),make(&layout,depth));
            }
        }
        if let Some(pipe)=active.programs.viewmodel_blend(){
            let layout=pipe.get_bind_group_layout(1);
            vm_map.insert(master_id,make(&layout,&blank));
        }
    }
    (world_map,vm_map)
 }
 // Transparent surfaces without glass still need a valid binding, but
 // only visible glass needs a full-sized copy of the opaque scene.
 fn scene_copy(d:&Device,p:&Programs,scene_w:u32,scene_h:u32,depth:&Image)->(Image,Vec<(w::TextureView,BindGroup)>){
    // Down to a few texels: frosted glass far from what is behind it blurs across the picture.
    let levels=scene_w.min(scene_h).ilog2().saturating_sub(1).max(1);
    let bytes=(0..levels).map(|k|(scene_w>>k)as usize*(scene_h>>k)as usize*8).sum();
    let texture=d.create_texture(&w::TextureDescriptor{label:Some("refraction scene"),size:w::Extent3d{width:scene_w,height:scene_h,depth_or_array_layers:1},
        dimension:w::TextureDimension::D2,format:HDR,mip_level_count:levels,sample_count:1,
        usage:w::TextureUsages::TEXTURE_BINDING|w::TextureUsages::RENDER_ATTACHMENT|w::TextureUsages::COPY_DST,view_formats:&[],texture_binding_view_dimension:None});
    let level=|k:u32|texture.create_view(&w::TextureViewDescriptor{base_mip_level:k,mip_level_count:Some(1),..Default::default()});
    let scene_levels=(1..levels).map(|k|(level(k),match k{
        1=>group(d,&p.scene_first,&[tex(1,&level(0)),tex(3,&depth.view),sample(4,&p.sampler)]),
        _=>group(d,&p.scene_level,&[tex(1,&level(k-1)),sample(4,&p.sampler)]),
    })).collect();
    let scene=Image{name:"refraction scene",width:scene_w,height:scene_h,bytes,view:texture.create_view(&Default::default()),texture};
    (scene,scene_levels)
 }
 fn veil(d:&Device,width:u32,height:u32)->Image{Image::new(d,"transparent veil",width,height,opaque::VEILED[2])}
 fn ensure_veil(&mut self,d:&Device,p:&Programs,r:&Persistent){
    if self.veil.width!=self.color.width||self.veil.height!=self.color.height{
        self.veil=Self::veil(d,self.color.width,self.color.height);
        let indirect_view=&self.signals.indirect.as_ref().or(self.indirect_fallback.as_ref()).expect("indirect gbuf or fallback").view;
        self.compose_indirect=Self::compose_indirect_group(d,p,indirect_view,&self.ssgi,&self.veil);
        self.dust=Self::dust_group(d,p,r,&r.closing,&self.depth,&self.water,&self.veil);
    }
 }
 fn ensure_glass(&mut self,d:&Device,p:&Programs){
    if self.scene.width!=self.color.width||self.scene.height!=self.color.height{
        (self.scene,self.scene_levels)=Self::scene_copy(d,p,self.color.width,self.color.height,&self.depth);
        (self.refract,self.viewmodel_refract)=Self::refract_groups(d,p,&self.scene,&self.depth);
        (self.custom_refract,self.custom_viewmodel_refract)=Self::custom_refract_groups(d,p,&self.scene,&self.depth);
        self.custom_generation=p.custom.generation();
    }
 }
 pub(super) fn ensure_viewmodel(&mut self,d:&Device){
    if self.viewmodel_depth.as_ref().is_none_or(|z|z.width!=self.color.width||z.height!=self.color.height){
        self.viewmodel_depth=Some(Image::new(d,"viewmodel depth",self.color.width,self.color.height,DEPTH));
    }
 }
 /// With `noted`, the signals keep what the pass for reflections reads of held equipment.
 fn viewmodel_attachments<'a>(&'a self,color:&'a w::TextureView,noted:bool)->[Option<w::RenderPassColorAttachment<'a>>;7]{
    let mut out=[
        attach(color,true),
        attach(&self.motion.view,true),
        None,None,None,None,None,
    ];
    for (slot,img) in out[2..].iter_mut().zip(self.signals.iter()){
        let mut a=attach(&img.view,true).unwrap();
        if self.signals.scatter.as_ref().is_some_and(|s|std::ptr::eq(s,img))
            ||self.signals.holds_indirect(img)
        {
            a.ops=w::Operations{load:w::LoadOp::Clear(w::Color::TRANSPARENT),store:w::StoreOp::Discard};
        }
        if noted&&[self.signals.notes(),self.signals.separated()].into_iter().flatten().any(|s|std::ptr::eq(s,img)){
            a.ops=w::Operations{load:w::LoadOp::Clear(w::Color::TRANSPARENT),store:w::StoreOp::Store};
        }
        *slot=Some(a);
    }
    out
 }
 /// Preserve color, motion, and active signal attachments when resuming the
 /// forward pass after a native `RenderStage::Opaque` plugin pass.
 fn continue_forward_attachments(&self,scatter:bool,keep_indirect:bool)->[Option<w::RenderPassColorAttachment<'_>>;7]{
    let mut out=[
        attach(&self.color.view,true),
        attach(&self.motion.view,true),
        None,None,None,None,None,
    ];
    for (slot,img) in out[2..].iter_mut().zip(self.signals.iter()){
        let mut a=attach(&img.view,true).unwrap();
        if (!scatter&&self.signals.scatter.as_ref().is_some_and(|s|std::ptr::eq(s,img)))
            ||(!keep_indirect&&self.signals.holds_indirect(img))
        {
            a.ops=w::Operations{load:w::LoadOp::Clear(w::Color::TRANSPARENT),store:w::StoreOp::Discard};
        }
        *slot=Some(a);
    }
    out
 }
 fn ensure_lens(&mut self,d:&Device,p:&Programs,u:&Buffer,exposure:&Buffer){
    if self.post.blur.width!=self.history[0].width||self.post.blur.height!=self.history[0].height{
        self.post=PostTargets::new(d,p,u,exposure,&self.color,&self.motion,&self.history,
            &self.bloom,true);
    }
 }
 /// A custom program reads the finished scene, particles included, so those
 /// scenes keep drawing particles into it.
 fn ensure_particles(&mut self,d:&Device,p:&Programs,early:&Buffer,u:&Buffer,exposure:&Buffer){
    if self.particles.is_none()&&self.custom.plan.is_none(){
        let layer=ParticleLayer::new(d,p,u,&self.motion,&self.history);
        self.aloft=Some(Aloft{
            present:std::array::from_fn(|i|group(d,&p.present_aloft,&[buf(0,u),tex(1,&self.history[i].view),tex(2,&self.motion.view),sample(4,&p.sampler),
                tex(5,&layer.open[1-i].view),tex(6,&self.bloom.half.view),tex(10,&self.bloom.quarter.view),buf(15,exposure),tex(54,&layer.image.view),tex(55,&layer.hidden.view)])),
            glow:std::array::from_fn(|i|self.bloom.bind_before(d,&p.bloom,early,&p.sampler,[&self.history[1-i],&self.motion],Some(&layer.image))),
        });
        self.particles=Some(layer);
    }
 }
 #[inline(never)]
 fn new(d:&Device,p:&Programs,r:&Persistent,dim:[u32;4],lens:bool)->Box<Self>{
    let [w,h,full_w,full_h]=dim;
    let color=Image::new(d,"opaque",w,h,HDR);
    let motion=Image::new(d,"motion",w,h,HDR);
    let depth=Image::new(d,"depth",w,h,DEPTH);
    let (scene,scene_levels)=Self::scene_copy(d,p,1,1,&depth);
    let (refract,viewmodel_refract)=Self::refract_groups(d,p,&scene,&depth);
    let (custom_refract,custom_viewmodel_refract)=Self::custom_refract_groups(d,p,&scene,&depth);
    let custom_generation=p.custom.generation();
    let viewmodel_depth=None;
    let hiz=Image::new(d,"visibility depth",w.div_ceil(8),h.div_ceil(8),TextureFormat::R32Float);
    let wide=Image::new(d,"coarse visibility depth",w.div_ceil(64),h.div_ceil(64),TextureFormat::R32Float);
    let reduce=group(d,&p.reduce,&[tex(5,&hiz.view),tex(7,&wide.view)]);
    let air_behind=medium::bind_behind(d,&p.medium,&wide.view);
    let contact=Image::storage(d,"contact",w.div_ceil(2).max(1),h.div_ceil(2).max(1),TextureFormat::R32Uint);
    let contact_trace=Image::storage(d,"contact trace",contact.width,contact.height,TextureFormat::R32Uint);
    let signals=p.signals.allocate(d,w,h);
    let indirect_fallback=signals.indirect.is_none().then(||Image::new(d,"indirect fallback",1,1,TextureFormat::Rgba16Uint));
    let (sw,sh)=if signals.indirect.is_some(){(contact.width,contact.height)}else{(1,1)};
    let ssgi_trace=Image::storage(d,"ssgi trace",sw,sh,HDR);
    let ssgi=Image::storage(d,"ssgi",sw,sh,HDR);
    let water=Image::new(d,"water and particles",w,h,HDR);
    let custom=graphics::Scratch::new(d,&p.graph,&r.closing,&water);
    let history=[Image::new(d,"history A",full_w,full_h,HDR),Image::new(d,"history B",full_w,full_h,HDR)];
    let bloom=crate::bloom::Pyramid::new(d,&p.bloom,&p.sampler,[full_w,full_h]);
    let u=&r.uniform;let s=&r.world;
    let glow=std::array::from_fn(|i|bloom.bind_before(d,&p.bloom,u,&p.sampler,[&history[1-i],&motion],None));
    let skin=p.skin.as_ref().zip(signals.scatter.as_ref()).map(|(filter,light)|crate::skin::bind(d,filter,u,&light.view,&depth.view));
    let select=p.select.bind(d,u,s,&hiz.view);
    let pyramid=group(d,&p.pyramid,&[tex(6,&depth.view),tex(7,&hiz.view)]);
    let u=&r.closing;
    let contact_pass=group(d,&p.contact_half,&[buf(0,u),tex(2,&motion.view),tex(3,&depth.view),tex(8,&r.shadow.view),tex(9,&contact_trace.view),sample(34,&p.shadow_filter)]);
    let contact_filter=group(d,&p.contact_filter,&[tex(7,&contact_trace.view),tex(9,&contact.view)]);
    let indirect_view=&signals.indirect.as_ref().or(indirect_fallback.as_ref()).expect("indirect gbuf or fallback").view;
    let ssgi_pass=Self::ssgi_groups(d,p,u,&color,&motion,&depth,&history,indirect_view,&ssgi_trace,&ssgi);
    let ssgi_filter=group(d,&p.ssgi_filter,&[buf(0,u),tex(3,&depth.view),tex(50,&ssgi_trace.view),tex(51,&ssgi.view)]);
    let clouds=crate::clouds::CloudTargets::new(d,&p.clouds,&r.clouds,&r.dome,u,&p.sampler,&p.tile,w,h,&depth);
    let compose=Self::compose_groups(d,p,r,&color,&motion,&depth,&contact,&clouds);
    let veil=Self::veil(d,1,1);
    let compose_indirect=Self::compose_indirect_group(d,p,indirect_view,&ssgi,&veil);
    let dust=Self::dust_group(d,p,r,&r.closing,&depth,&water,&veil);
    let spatial=group(d,&p.spatial,&[buf(0,u),tex(1,&custom.result(&water).view),sample(4,&p.sampler)]);
    let taa=std::array::from_fn(|i|group(d,&p.temporal,&[buf(0,u),tex(1,&custom.result(&water).view),tex(2,&motion.view),sample(4,&p.sampler),tex(5,&history[1-i].view),buf(15,&r.exposure)]));
    let post=PostTargets::new(d,p,u,&r.exposure,&color,&motion,&history,&bloom,lens);
    Box::new(Self{veil,veiled:Default::default(),signals,skin,glossy:None,vis:None,custom_gbuf:None,#[cfg(not(target_arch="wasm32"))]notes:None,custom,clouds,scene,refract,viewmodel_refract,custom_refract,custom_viewmodel_refract,custom_generation,viewmodel_depth,scene_levels,color,motion,depth,hiz,wide,reduce,air_behind,contact,contact_trace,indirect_fallback,ssgi_trace,ssgi,water,history,post,bloom,select,pyramid,contact_pass,contact_filter,ssgi_pass,ssgi_filter,compose,compose_indirect,dust,particles:None,aloft:None,glow,shown:Default::default(),bare:Default::default(),taa,spatial})
 }
 fn resolved(&self)->&Image{self.custom.result(&self.water)}
 fn dimensions(&self)->[u32;4]{[self.color.width,self.color.height,self.history[0].width,self.history[0].height]}
 // Render-resolution targets grow with scale. Resolve history, post FX,
 // bloom, UI and world data are independent of the internal pixel count.
 fn scalable_bytes(&self)->usize{
    [&self.scene,&self.color,&self.motion,&self.depth,&self.hiz,&self.wide,
     &self.contact,&self.contact_trace,&self.ssgi_trace,&self.ssgi,&self.water].into_iter()
        .chain(self.viewmodel_depth.iter()).chain(self.particles.iter().flat_map(|v|[&v.image,&v.hidden]))
        .chain(self.signals.iter()).chain(&self.custom.images).map(|i|i.bytes).sum::<usize>()
        +self.glossy_bytes()
        +self.vis.as_ref().map_or(0,|v|v.bytes)
        +self.custom_gbuf.as_ref().map_or(0,|c|c.memory())+self.note_bytes()
 }
 fn glossy_bytes(&self)->usize{self.glossy.as_ref().map_or(0,|g|g.images().iter().map(|i|i.bytes).sum())}
 fn allocations(&self)->[&Image;21]{[&self.scene,&self.color,&self.motion,&self.depth,&self.hiz,&self.wide,&self.contact,&self.contact_trace,&self.ssgi_trace,&self.ssgi,&self.water,&self.history[0],&self.history[1],&self.post.blur,&self.post.vel_tile,&self.post.vel_max,&self.post.dof_coc,&self.post.dof_near_tile,&self.post.dof_near,&self.post.dof_far,&self.bloom.half]}
}

#[wasm_bindgen]
pub struct Renderer{
   pub(crate) device:Device,pub(crate) queue:crate::post::Post,output:Option<w::Surface<'static>>,pub(crate) config:w::SurfaceConfiguration,
   presentation:presentation::Presentation,
   reel:crate::reel::Reel,
   /// The shadows and the bounced light of this picture are still to come.
   unlit:bool,
   pub(crate) overlay:Option<Box<crate::ui::Overlay>>,
   pub(crate) debug_draw:crate::debug_draw::Pass,
   device_info:Value,program:Box<Programs>,native_plugins:Vec<Box<dyn crate::plugin::RenderPluginInstance>>,water_records_fallback:Buffer,steady:Box<Persistent>,bind:SteadyBindings,targets:Box<Targets>,
   grade:world::grading::Grade,optics:Option<world::grading::Optics>,resolve:Option<[u32;2]>,requested_scale:f32,quality:quality::Quality,
   anti_aliasing:quality::AntiAliasing,
   cluster_error_scale:f32,
   /// Whether this frame draws the geometry of materials that can once, with
   /// a note of its triangle per pixel. See notes.rs.
   #[cfg(not(target_arch="wasm32"))]noting:bool,
   #[cfg(not(target_arch="wasm32"))]present_modes:Vec<w::PresentMode>,
   #[cfg(not(target_arch="wasm32"))]vsync:crate::scalability::Vsync,
   journal:Journal,frame:Box<Frame>,frames:u32,generation:u32,last_tick:u32,
   /// `Game::renderer_epoch` of the last frame: a loaded save or another level has a new one.
   shown_epoch:u32,compact:bool,tier:crate::tier::Tier,render_budgets:crate::tier::RenderBudgets,pools:crate::pools::Pools,fault:Arc<Mutex<Option<String>>>,
   survey:Option<survey::Survey>,film:Option<cinema::Film>,lead:cinema::Lead,plugin_lead:film_history::PluginLead,cpu:[f32;3],clock:Option<crate::timing::Timer>,light_frame:u32,
   /// Views after the first, and every view's display rectangle. Both are empty for a single full view.
   subs:Vec<views::Sub>,ports:Vec<[u32;4]>,
   /// Lazy per-slot targets for secondary RenderTarget cameras (0 bytes until activated).
   /// Boxed: four of them in here would be nearly half of the renderer.
   rtt_slots:[Option<Box<rtt::RttSlot>>;world::MAX_RENDER_TARGETS],
   /// Previous frame's stable bend row keys for key-matched stir heat (`bends.rs`).
   bend_keys:crate::bends::Keys,
   /// Previous viewmodel clip matrix for view 0 motion vectors, and whether the active view draws viewmodels.
   viewmodel_clip:Option<Mat4>,viewmodel_active:bool,
   #[cfg(target_arch="wasm32")]live:Option<Box<diagnostics::LiveInspector>>,
   /// Compiles later pipelines off the frame, where the host can.
   #[cfg(target_arch="wasm32")]pub(crate) pipelines:Option<PipelineBatch>,
   reference:std::cell::RefCell<Option<diagnostics::Reference>>,
   shadow_attribution:Option<crate::shadow_attribution::ShadowAttribution>,
   frozen_shadow_attribution:Option<crate::shadow_attribution::ShadowAttribution>,
   #[cfg(not(target_arch="wasm32"))]capture:Option<native::Capture>,
   /// When the device was ready and when its pipelines were, by `timestamp`.
   #[cfg(not(target_arch="wasm32"))]opened:[f64;2],
   switching:bool,possible:Kinds,
   #[cfg(not(target_arch="wasm32"))]later:Option<later::Later>,
   /// The kinds that the next level opens with, and what it needs beside them.
   first:Kinds,ahead:later::Needs,
   /// Each picture must be final, as nobody sees the next one. Set without a
   /// window and with `wholeTextures`.
   pub(crate) exact:bool,
   /// The wider surface group being compiled now.
   #[cfg(not(target_arch="wasm32"))]behind:Option<later::Behind>,
   #[cfg(target_arch="wasm32")]behind:Option<later::Group>,
   /// The module of the pipelines being compiled now.
   #[cfg(target_arch="wasm32")]later:Option<w::ShaderModule>,
   #[cfg(target_arch="wasm32")]presented:crate::output::Presented,
   cells:far_field::Field,
   /// Offline path-traced pictures. Idle in every real-time frame.
   #[cfg(any(test,feature="path-tracer"))]path:path_tracer::Tracer,
   /// SDR or extended-range presentation, and the display's headroom.
   pub(crate) output_mode:crate::output::Output,
}
/// A browser build has 1 MiB of stack in all, and every hand-over of a renderer copies it there
/// up to three times. Put large parts behind a `Box`, and create them in a function of their
/// own, so that they leave the stack before the next one starts.
#[cfg(target_arch="wasm32")]const _:()=assert!(std::mem::size_of::<Renderer>()<=8*1024);
const MAX_DISPLAY_DIM:u32=16_384;
/// Metres that the camera may move in a frame and still keep what the last frames
/// showed. A view from far away slides fast over the ground and stays the same picture.
fn jump_limit(view:f32)->f32{(view*0.1).max(8.)}
const MAX_RENDER_SCALE:f32=2.0;
fn display_dims(w:u32,h:u32,max_dim:u32)->[u32;2]{
    let cap=max_dim.clamp(8,MAX_DISPLAY_DIM);
    [w.clamp(8,cap),h.clamp(8,cap)]
}
fn resolve_dims(display:[u32;2],resolve:Option<[u32;2]>)->[u32;2]{
    match resolve{
        Some([rw,rh]) if rw>0&&rh>0=>[rw.clamp(8,display[0]),rh.clamp(8,display[1])],
        _=>display,
    }
}
fn dims(w:u32,h:u32,scale:f32,max_dim:u32)->[u32;4]{
    let cap=max_dim.clamp(8,MAX_DISPLAY_DIM);
    let [x,y]=display_dims(w,h,cap);
    let max_even=(cap&!1).max(8);
    let max_scale=(max_even as f32/x as f32).min(max_even as f32/y as f32);
    let s=(if scale.is_finite(){scale.clamp(0.46,MAX_RENDER_SCALE)}else{1.}).min(max_scale);
    let inner=|v:u32|(((v as f32*s)as u32).max(8).next_multiple_of(2)).min(max_even);
    [inner(x),inner(y),x,y]
}
/// Non-mobile tiers pass the host's scale through unchanged.
fn tier_dims(w:u32,h:u32,scale:f32,tier:crate::tier::Tier,max_dim:u32)->[u32;4]{
    let [x,y]=display_dims(w,h,max_dim);
    dims(x,y,tier.internal_scale(scale,x,y),max_dim)
}
fn target_scale([drawn,_,shown,_]:[u32;4])->f32{
    drawn as f32/shown as f32
}
#[path="planar.rs"]pub(crate) mod planar;
#[cfg(any(test,feature="path-tracer"))]#[path="path_tracer.rs"]pub(crate) mod path_tracer;
impl Renderer{
    /// Hand over the traced picture in place of the resolved one, if this draw
    /// shows one.
    #[cfg(any(test,feature="path-tracer"))]
    fn path_resolve(&self,e:&mut w::CommandEncoder,from:&w::TextureView,to:&w::TextureView)->bool{
        let shown=self.path.shown();
        if shown{self.path.resolve(&self.device,e,from,to)}
        shown
    }
    #[cfg(not(any(test,feature="path-tracer")))]
    #[inline(always)]
    fn path_resolve(&self,_:&mut w::CommandEncoder,_:&w::TextureView,_:&w::TextureView)->bool{false}
}
struct Context{
    device:Device,queue:Queue,output:Option<w::Surface<'static>>,config:w::SurfaceConfiguration,
    device_info:Value,clock:Option<crate::timing::Timer>,fault:Arc<Mutex<Option<String>>>,
    output_mode:crate::output::Output,
    #[cfg(not(target_arch="wasm32"))]software:bool,
    #[cfg(not(target_arch="wasm32"))]probe:crate::card::Probe,
    #[cfg(not(target_arch="wasm32"))]present_modes:Vec<w::PresentMode>,
    #[cfg(not(target_arch="wasm32"))]vsync:crate::scalability::Vsync,
}
#[cfg(not(target_arch="wasm32"))]
impl Context{
    /// Make the swapchain. A window has only one, so the renderer before this
    /// one must have let go of its surface. Making it can send the window
    /// messages, which its own thread answers.
    fn present(&self){if let Some(output)=&self.output{output.configure(&self.device,&self.config)}}
}
/// Optional trailing argument of `Renderer.connect`. Absent fields keep the
/// automatic choice, so existing callers are unaffected.
#[derive(Deserialize,Default)]
#[serde(default,rename_all="camelCase",deny_unknown_fields)]
pub(crate) struct ConnectOptions{
    /// Force one block format for testing: `bc7`, `astc`, `etc2` or `rgba8`.
    /// A format the adapter lacks falls back to `rgba8`.
    textures:Option<String>,
    /// Quality tier: `mobile`, `compact`, `standard`, `high` or `ultra`.
    /// Absent, the `compact` argument selects Standard or Compact as before.
    /// `auto` lets the project or the graphics card choose.
    tier:Option<String>,
    /// Keep every texture at full detail, whatever the pool. For films and
    /// captures, which wait for all of them and have no frame rate to hold.
    #[serde(default)] whole_textures:bool,
    /// Pretend the graphics card has this much memory. For tests.
    #[cfg_attr(target_arch="wasm32",allow(dead_code))]
    #[serde(rename="graphicsMemoryMiB")] graphics_memory_mib:Option<u32>,
    /// Display output: `auto`, `sdr` or `hdr`. Absent, SDR as before.
    output:Option<String>,
    /// `high` or `standard`, from the page's `dynamic-range` media query,
    /// which a worker cannot evaluate.
    display_range:Option<String>,
    /// Fixed HDR headroom: the multiple of SDR white highlights may reach.
    headroom:Option<f32>,
    /// Swapchain vertical sync preference on desktop: `on`, `adaptive` or `off`.
    #[cfg_attr(target_arch="wasm32",allow(dead_code))]
    vsync:Option<String>,
}
impl ConnectOptions{
    fn parse(text:Option<String>)->JsResult<Self>{
        text.map_or(Ok(Self::default()),|t|world::parse_json(&t).map_err(err))
    }
}
/// One compression feature at most. BC stays first, so a desktop device
/// is created with exactly the features it had before ASTC and ETC2.
fn texture_feature(available:w::Features,forced:Option<&str>)->JsResult<w::Features>{
    use art::material::block::Format;
    let has=|f|available.contains(f);
    let [bc,astc,etc2]=[w::Features::TEXTURE_COMPRESSION_BC,w::Features::TEXTURE_COMPRESSION_ASTC,w::Features::TEXTURE_COMPRESSION_ETC2];
    let format=match forced{
        None=>Format::select(has(bc),has(astc),has(etc2)),
        Some("bc7")=>Format::select(has(bc),false,false),
        Some("astc")=>Format::select(false,has(astc),false),
        Some("etc2")=>Format::select(false,false,has(etc2)),
        Some("rgba8")=>Format::Rgba8,
        Some(other)=>return Err(err(format!("unknown texture format {other}"))),
    };
    Ok(match format{Format::Bc7=>bc,Format::Astc4x4=>astc,Format::Etc2Rgba8=>etc2,Format::Rgba8=>w::Features::empty()})
}
#[cfg(target_arch="wasm32")]
type Canvas=web_sys::OffscreenCanvas;
#[cfg(target_arch="wasm32")]
fn surface_target(canvas:Canvas)->w::SurfaceTarget<'static>{w::SurfaceTarget::OffscreenCanvas(canvas)}
#[cfg(not(target_arch="wasm32"))]
use native::{Canvas,surface_target};
// The default WebGPU device can be smaller than its adapter. Size storage
// buffers for this scene's model pages. Cluster eviction may shrink either
// allocation further, so leave the final check to Visuals::new.
#[cfg(any(target_arch = "wasm32", test))]
fn web_model_limits(adapter: &w::Limits, pages: impl Iterator<Item = (u32, u32)>) -> w::Limits {
    let (blocks, words) = pages.fold((0u64, 0u64), |(v, i), (nv, ni)| {
        (v.saturating_add(u64::from(nv)), i.saturating_add(u64::from(ni)))
    });
    let bytes = blocks.saturating_mul(crate::visual::BLOCK as u64).max(words.saturating_mul(4));
    let mut limits = w::Limits::default();
    // One device serves later levels and live edits too. This limit reserves
    // no memory: Materials::new allocates only the layers each scene needs.
    limits.max_texture_array_layers = adapter.max_texture_array_layers
        .min(art::material::MAX_LAYERS as u32);
    limits.max_buffer_size = limits.max_buffer_size.max(bytes).min(adapter.max_buffer_size);
    limits.max_storage_buffer_binding_size = limits.max_storage_buffer_binding_size
        .max(bytes).min(adapter.max_storage_buffer_binding_size).min(limits.max_buffer_size);
    limits
}

#[test]
fn display_and_internal_dims_support_high_res_supersampling_and_clamp_to_device() {
    use crate::tier::Tier;
    // 5K, 8K, ultrawide, and portrait 4K pass through unclipped on a 16K device.
    assert_eq!(display_dims(5120, 1440, 16_384), [5120, 1440]);
    assert_eq!(display_dims(5120, 2880, 16_384), [5120, 2880]);
    assert_eq!(display_dims(7680, 4320, 16_384), [7680, 4320]);
    assert_eq!(display_dims(1920, 3840, 16_384), [1920, 3840]);
    // Static safety ceiling at 16384 even if adapter reports larger.
    assert_eq!(display_dims(20_000, 20_000, u32::MAX), [16_384, 16_384]);
    // Device max_texture_dimension_2d clamps 8K-only adapters cleanly.
    assert_eq!(display_dims(10_240, 4320, 8192), [8192, 4320]);
    assert_eq!(display_dims(2, 4, 8192), [8, 8]);

    // Supersampling up to 2.0 on a 16K device.
    assert_eq!(dims(1920, 1080, 1.0, 16_384), [1920, 1080, 1920, 1080]);
    assert_eq!(dims(1920, 1080, 1.5, 16_384), [2880, 1620, 1920, 1080]);
    assert_eq!(dims(1920, 1080, 2.0, 16_384), [3840, 2160, 1920, 1080]);
    assert_eq!(dims(1920, 1080, 2.5, 16_384), [3840, 2160, 1920, 1080]);
    assert_eq!(dims(5120, 2880, 2.0, 16_384), [10_240, 5760, 5120, 2880]);
    // Supersampling on an 8K device clamps cleanly to max_texture_dimension_2d while keeping even dims and aspect.
    let ss_8k = dims(5120, 2880, 2.0, 8192);
    assert_eq!(ss_8k, [8192, 4608, 5120, 2880]);
    assert!(ss_8k[0] % 2 == 0 && ss_8k[1] % 2 == 0 && ss_8k[0] <= 8192 && ss_8k[1] <= 8192);
    // Lower bound and non-finite fallback.
    assert_eq!(dims(1920, 1080, 0.2, 16_384), [884, 496, 1920, 1080]);
    assert_eq!(dims(1920, 1080, f32::NAN, 16_384), [1920, 1080, 1920, 1080]);
    // Non-mobile tiers pass supersampling through; Mobile keeps its 0.8 / 960x540 cap.
    assert_eq!(tier_dims(1920, 1080, 1.5, Tier::Ultra, 16_384), [2880, 1620, 1920, 1080]);
    let mobile = tier_dims(1920, 1080, 2.0, Tier::Mobile, 16_384);
    assert_eq!(mobile, [960, 540, 1920, 1080]);
    let pinned = tier_dims(1280, 720, 1., Tier::Mobile, 8192);
    assert_eq!(pinned, [960, 540, 1280, 720]);
    assert_eq!(target_scale(pinned), 0.75);
    assert_eq!(quality::tsr_jitter_phases(target_scale(pinned)), 16);
    assert_eq!(quality::tsr_jitter_phases(target_scale(dims(1280, 720, 1., 8192))), 8);
    let moved = dims(1920, 1080, 0.501, 8192);
    assert_eq!(moved, [962, 542, 1920, 1080]);
    assert_eq!(dims(1920, 1080, 0.5011, 8192), moved);
    assert_ne!(dims(1920, 1080, 0.5, 8192), moved);
    assert_eq!(dims(1920, 1080, 2., 2049), [2048, 1152, 1920, 1080]);
    assert_eq!(resolve_dims([1280, 720], Some([602, 0])), [1280, 720]);
    assert_eq!(resolve_dims([721, 209], Some([850, 450])), [721, 209]);
}

#[test]
fn web_model_limits_follow_scene_and_adapter() {
    let base = w::Limits::default();
    // The build warns about a scene with more.
    assert_eq!(base.max_texture_array_layers as usize, art::material::BROWSER_LAYERS);
    let large = w::Limits {
        max_buffer_size: 1 << 30,
        max_storage_buffer_binding_size: 512 << 20,
        max_texture_dimension_2d: base.max_texture_dimension_2d * 2,
        ..base.clone()
    };
    let pages = [(400_000, 8_000_000), (300_000, 14_000_000)];
    assert_eq!(web_model_limits(&base, pages.into_iter()), base);
    assert_eq!(web_model_limits(&large, [(77, 21)].into_iter()), base);
    let bytes = 700_000 * 256;
    assert_eq!(web_model_limits(&large, pages.into_iter()), w::Limits {
        max_storage_buffer_binding_size: bytes, ..base.clone()
    });
    let indices = web_model_limits(&large, [(2, 80_000_000)].into_iter());
    assert_eq!(indices.max_buffer_size, 320_000_000);
    assert_eq!(indices.max_storage_buffer_binding_size, 320_000_000);
    let capped = web_model_limits(&large, [(u32::MAX, u32::MAX)].into_iter());
    assert_eq!(capped.max_buffer_size, large.max_buffer_size);
    assert_eq!(capped.max_storage_buffer_binding_size, large.max_storage_buffer_binding_size);
}

#[test]
fn web_model_limits_request_supported_material_layers_even_on_a_small_first_level() {
    let base = w::Limits::default();
    let ceiling = art::material::MAX_LAYERS as u32;
    for (available, expected) in [(256, 256), (1024, 1024), (2002, 2002), (2048, ceiling)] {
        let adapter = w::Limits { max_texture_array_layers: available, ..base.clone() };
        let actual = web_model_limits(&adapter, std::iter::empty());
        assert_eq!(actual, w::Limits { max_texture_array_layers: expected, ..base.clone() });
    }
}

/// A browser keeps the device of its first level, and a later level can have
/// far more pages.
#[test]
fn a_later_level_keeps_its_page_pool_inside_the_first_levels_limits() {
    use crate::tier::Tier;
    let stride = crate::visual::BLOCK;
    let adapter = w::Limits { max_buffer_size: 4 << 30, max_storage_buffer_binding_size: 2 << 30, ..Default::default() };
    let small = [(4_000, 70_000); 20];
    // Rich in vertices, rich in indices, and even.
    let scenes = [[(12_000, 10_000); 300], [(600, 500_000); 300], [(5_000, 90_000); 300]];
    for first in [&small[..], &scenes[0], &scenes[1], &scenes[2]] {
        let limits = web_model_limits(&adapter, first.iter().copied());
        for tier in [Tier::Mobile, Tier::Compact, Tier::Standard, Tier::High, Tier::Ultra] {
                        for later in &scenes {
                let largest = later[0].0 as usize * stride + later[0].1 as usize * 4;
                let budget = crate::visual::fit_residency_budget(tier.geometry_budget(), [0; 2], later, [limits.max_storage_buffer_binding_size as usize; 2]);
                let pool = crate::residency::Residency::new(budget, stride, later);
                let (vertices, indices) = pool.pool();
                assert!(vertices as u64 * stride as u64 <= limits.max_storage_buffer_binding_size, "{tier:?} {vertices}");
                assert!(indices as u64 * 4 <= limits.max_storage_buffer_binding_size, "{tier:?} {indices}");
                // A device that allows more does not make the pool larger.
                assert!(pool.pool_bytes() <= tier.geometry_budget() + 2 * largest, "{tier:?}");
            }
        }
    }
}
async fn connect_surface(canvas:Option<Canvas>,w:u32,h:u32,options:&ConnectOptions,#[cfg(target_arch="wasm32")]pages:&[art::scene::Page],#[cfg(not(target_arch="wasm32"))]attempt:&crate::backend::Attempt)->JsResult<Context>{
      #[cfg(target_arch="wasm32")]
      let instance=w::Instance::default();
      #[cfg(not(target_arch="wasm32"))]
      let instance=w::Instance::new(w::InstanceDescriptor{backends:attempt.backends,backend_options:crate::backend::options(),flags:crate::backend::flags(attempt.backends),..w::InstanceDescriptor::new_without_display_handle_from_env()});
      let output=match canvas{
         Some(canvas)=>Some(instance.create_surface(surface_target(canvas)).map_err(err)?),
         None=>{
            #[cfg(target_arch="wasm32")]
            return Err(err("headless rendering is not supported on wasm32"));
            #[cfg(not(target_arch="wasm32"))]
            None
         }
      };
      #[cfg(not(target_arch="wasm32"))]
      let software_fallback=attempt.software;
      #[cfg(target_arch="wasm32")]
      let software_fallback=false;
      let power_preference=if software_fallback{w::PowerPreference::LowPower}else{w::PowerPreference::HighPerformance};
      let adapter=instance.request_adapter(&w::RequestAdapterOptions{power_preference,compatible_surface:output.as_ref(),force_fallback_adapter:software_fallback,..Default::default()}).await.map_err(err)?;
      let info=adapter.get_info();
      #[cfg(not(target_arch="wasm32"))]
      {attempt.chose(info.backend);crate::journal::card(&info);}
      let features=adapter.features();
      let blocks=texture_feature(features,options.textures.as_deref())?;
      let requested=features&(w::Features::TIMESTAMP_QUERY|w::Features::SHADER_F16)|blocks;
      #[cfg(not(target_arch="wasm32"))]
      let requested=requested|features&(w::Features::PRIMITIVE_INDEX|w::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS)|if crate::ray_query::wanted(&adapter){w::Features::EXPERIMENTAL_RAY_QUERY}else{w::Features::empty()};
      let has=|f|requested.contains(f);
      let texture_format=art::material::block::Format::select(has(w::Features::TEXTURE_COMPRESSION_BC),has(w::Features::TEXTURE_COMPRESSION_ASTC),has(w::Features::TEXTURE_COMPRESSION_ETC2));
      #[cfg_attr(target_arch="wasm32",allow(unused_mut))]
      let mut device_info=json!({"name":info.name,"backend":format!("{:?}",info.backend),"vendor":info.vendor,
         "model":format!("{:?}",info.device_type),"headless":output.is_none(),"softwareFallback":software_fallback,
         "timestampsAvailable":features.contains(w::Features::TIMESTAMP_QUERY),
         "f16Available":features.contains(w::Features::SHADER_F16),"f16Enabled":requested.contains(w::Features::SHADER_F16),
         "bcAvailable":features.contains(w::Features::TEXTURE_COMPRESSION_BC),
         "bc7Enabled":requested.contains(w::Features::TEXTURE_COMPRESSION_BC),
         "astcAvailable":features.contains(w::Features::TEXTURE_COMPRESSION_ASTC),
         "etc2Available":features.contains(w::Features::TEXTURE_COMPRESSION_ETC2),
         "textureCompression":texture_format.name(),"rayQueries":requested.contains(w::Features::EXPERIMENTAL_RAY_QUERY)});
      #[cfg(target_arch="wasm32")]
      let descriptor=w::DeviceDescriptor{
          label:Some("Game renderer"),
          required_features:requested,
          required_limits:web_model_limits(&adapter.limits(),pages.iter().map(|p|p.room(false).into())),
          ..Default::default()
      };
      #[cfg(not(target_arch="wasm32"))]
      let descriptor=w::DeviceDescriptor{label:Some("Game renderer"),required_features:requested,required_limits:adapter.limits(),..Default::default()};
      #[cfg(target_arch="wasm32")]
      let (device,queue)=adapter.request_device(&descriptor).await.map_err(err)?;
      // A request with ray queries that fails is made again without them.
      #[cfg(not(target_arch="wasm32"))]
      let (device,queue)=crate::ray_query::request_device(&adapter,descriptor).await.map_err(err)?;
      let granted=device.limits();
      device_info["limits"]=json!({
         "maxTextureDimension2d":granted.max_texture_dimension_2d,
         "maxTextureArrayLayers":granted.max_texture_array_layers,
         "maxStorageBuffersPerShaderStage":granted.max_storage_buffers_per_shader_stage,
         "maxSampledTexturesPerShaderStage":granted.max_sampled_textures_per_shader_stage,
         "maxBufferSize":granted.max_buffer_size,
         "maxStorageBufferBindingSize":granted.max_storage_buffer_binding_size,
         "maxUniformBufferBindingSize":granted.max_uniform_buffer_binding_size,
      });
      #[cfg(not(target_arch="wasm32"))]
      ray_query_report(&device,&mut device_info);
      #[cfg(not(target_arch="wasm32"))]
      {
         device_info["failedBackends"]=crate::backend::failures();
         if info.backend==w::Backend::Dx12{device_info["shaderCompiler"]=json!(if crate::backend::unfit(info.backend).is_none(){"DXC"}else{"FXC"});}
      }
      let clock=crate::timing::Timer::new(&device,&queue);
      #[cfg(not(target_arch="wasm32"))]
      let backend=info.backend;
      let fault=Arc::new(Mutex::new(None::<String>));let errors=fault.clone();
      device.on_uncaptured_error(Arc::new(move|e:w::Error|{
         let text=e.to_string();
         #[cfg(target_arch="wasm32")]
         web_sys::console::error_1(&text.clone().into());
         #[cfg(not(target_arch="wasm32"))]
         crate::journal::say(&text);
         // The driver could not do what wgpu had accepted.
         #[cfg(not(target_arch="wasm32"))]
         let text=if matches!(e,w::Error::Internal{..}){crate::backend::gave_out(backend,software_fallback,text)}else{text};
         let mut fault=errors.lock().unwrap();
         // What fails on a lost device is a consequence.
         if !fault.as_ref().is_some_and(|f|f.starts_with("device_lost")){*fault=Some(text)}
      }));
      let loss=fault.clone();
      #[cfg(windows)]
      let witness=crate::loss::Witness::of(&device);
      device.set_device_lost_callback(move|reason,message|{
         #[cfg(not(target_arch="wasm32"))]
         let message=if message.is_empty(){"Device was given back".into()}else{message};
         #[cfg(windows)]
         let message=witness.reason().map_or(message.clone(),|why|format!("{message}. {why}"));
         #[cfg(not(target_arch="wasm32"))]
         crate::journal::say(&format!("The graphics device is lost: {message}"));
         *loss.lock().unwrap()=Some(format!("device_lost: {reason:?} {message}"))
      });
      let dim=dims(w,h,1.,granted.max_texture_dimension_2d);
      let hint=match options.display_range.as_deref(){None=>None,Some("high")=>Some(true),Some("standard")=>Some(false),
         Some(other)=>return Err(err(format!("unknown display range {other}: expected high or standard")))};
      if options.headroom.is_some_and(|h|!(1. ..=world::grading::MAX_HEADROOM).contains(&h)){return Err(err("headroom must be in [1,64]"))}
      let request=crate::output::Request::parse(options.output.as_deref()).map_err(err)?;
      #[cfg(not(target_arch="wasm32"))]
      let requested_vsync=match options.vsync.as_deref(){
         None=>crate::scalability::Vsync::On,
         Some(mode)=>crate::scalability::Vsync::parse(mode).ok_or_else(||err(format!("unknown vsync mode {mode}: expected on, adaptive or off")))?,
      };
      #[cfg(not(target_arch="wasm32"))]
      let mut present_modes=vec![w::PresentMode::Fifo];
      #[cfg(not(target_arch="wasm32"))]
      let mut vsync=crate::scalability::Vsync::On;
      let (config,output_mode)=match &output{
         Some(output)=>{
            #[cfg_attr(not(target_arch="wasm32"),allow(unused_mut))]
            let mut config=output.get_default_config(&adapter,dim[2],dim[3]).ok_or_else(||err("surface format unavailable"))?;
            #[cfg(not(target_arch="wasm32"))]
            {
               present_modes=output.get_capabilities(&adapter).present_modes;
            }
            #[cfg(not(target_arch="wasm32"))]
            let mut config=native::surface_config(output,&adapter,config);
            #[cfg(not(target_arch="wasm32"))]
            {
               if let Some(pm)=requested_vsync.resolve(&present_modes){
                  config.present_mode=pm;
                  vsync=requested_vsync;
               }else{
                  config.present_mode=w::PresentMode::Fifo;
                  vsync=crate::scalability::Vsync::On;
               }
            }
            let output_mode=crate::output::Output::configure(output,&adapter,&mut config,request,hint,options.headroom);
            // On the desktop, `Context::present` does it on the window's own thread.
            #[cfg(target_arch="wasm32")]
            output.configure(&device,&config);
            (config,output_mode)
         }
         None=>{
            #[cfg(not(target_arch="wasm32"))]
            {
               let mut config=w::SurfaceConfiguration{
                  usage:w::TextureUsages::RENDER_ATTACHMENT|w::TextureUsages::COPY_SRC,
                  format:TextureFormat::Bgra8Unorm,
                  width:dim[2],
                  height:dim[3],
                  present_mode:w::PresentMode::Fifo,
                  desired_maximum_frame_latency:1,
                  alpha_mode:w::CompositeAlphaMode::Opaque,
                  view_formats:vec![],
                  color_space:w::SurfaceColorSpace::Srgb,
               };
               let output_mode=crate::output::Output::headless(&mut config,request,options.headroom);
               (config,output_mode)
            }
            #[cfg(target_arch="wasm32")]
            unreachable!("headless rendering is not supported on wasm32")
         }
      };
      Ok(Context{device,queue,output,config,device_info,clock,fault,output_mode,
         #[cfg(not(target_arch="wasm32"))]software:attempt.software,
         #[cfg(not(target_arch="wasm32"))]probe:crate::card::Probe::new(&adapter,options.graphics_memory_mib),
         #[cfg(not(target_arch="wasm32"))]present_modes,
         #[cfg(not(target_arch="wasm32"))]vsync})
}
/// Which path the probe rays take, and why, in the report's device.
#[cfg(not(target_arch="wasm32"))]
fn ray_query_report(device:&Device,info:&mut Value){
      info["rayQueries"]=json!(crate::ray_query::enabled(device));
      info["rayQueryPath"]=crate::ray_query::device_report(device);
}
/// Once the traced structures fail, both probes and forward rays take the walk
/// for the session: drop the structures and rebuild probe + forward pipelines
/// without ray queries. Returns whether it rebuilt, so bindings follow.
#[cfg(not(target_arch="wasm32"))]
fn settle_ray_queries(device:&Device,program:&mut Programs,transport:&mut Transport)->bool{
      if !transport.hardware.as_ref().is_some_and(|h|h.failed()){return false}
      transport.hardware=None;
      program.update=crate::ray_query::probe_pipeline(device);
      program.glossy=program.glossy.take().map(|g|crate::glossy::Programs::new(device,g.keep));
      if program.surface.ray_queries{
          let want_resolve=program.custom.deferred_opaque_masters()>0||program.surface.custom_resolve_ready();
          program.surface=SurfacePrograms::new(device,program.visuals.is_some(),program.graph.spec.as_ref(),program.signals,program.forward,program.detail,program.rtt,program.held(),want_resolve);
          let env=program.env_key();
          program.custom.reconcile_env(device,program.graph.spec.as_ref(),env);
      }
      true
}
impl Renderer{
    /// Supported display resolves in default-first order.
    pub const ANTI_ALIASING_MODES:[&'static str;3]=[
        quality::AntiAliasing::Tsr.name(),quality::AntiAliasing::Fxaa.name(),quality::AntiAliasing::Off.name(),
    ];
    pub(crate) fn arm_source(&self)->(&Manifest,[u32;4],u32){
        (&self.steady.world.manifest,self.targets.dimensions(),self.steady.world.model_generation)
    }
}
/// The host's hook for compiling the startup pipelines together, since wgpu has
/// no asynchronous pipeline call. See `pipelineBatch` in `web/pipelines.mjs`.
#[cfg(target_arch="wasm32")]
#[wasm_bindgen]
extern "C"{
    pub type PipelineBatch;
    /// Start compiling each pipeline that is created, and return stand-ins.
    #[wasm_bindgen(method)]
    pub fn collect(this:&PipelineBatch);
    /// Restore the device's own calls and wait for the compiled pipelines.
    #[wasm_bindgen(method)]
    pub async fn compile(this:&PipelineBatch);
    /// Return the compiled pipelines, in the same order.
    #[wasm_bindgen(method)]
    pub fn replay(this:&PipelineBatch);
    #[wasm_bindgen(method)]
    pub fn finish(this:&PipelineBatch);
    /// A new group, for pipelines that a frame first asks for later.
    #[wasm_bindgen(method)]
    pub fn again(this:&PipelineBatch)->PipelineBatch;
}
#[cfg(target_arch="wasm32")]
#[wasm_bindgen]
impl Renderer{
   #[wasm_bindgen(js_name=connect)]
   pub async fn connect(canvas:web_sys::OffscreenCanvas,game:&Game,manifest_text:String,base:Vec<u8>,compact:bool,w:u32,h:u32,scale:f32,fixed_products:Option<bool>,resolve_w:Option<u32>,resolve_h:Option<u32>,options:Option<String>,pipelines:Option<PipelineBatch>)->JsResult<Renderer>{
      Self::assemble(canvas,game,manifest_text,base,compact,w,h,scale,fixed_products,resolve_w,resolve_h,options,pipelines).await
   }
   #[wasm_bindgen(js_name=backgroundSlice)]
   pub fn background_slice(&mut self,data:&js_sys::Uint8Array,offset:u32)->JsResult<u32>{self.background_rows(data,offset)}
   /// A JS-owned prepared packet, not a Rust slice. No full-pyramid copy.
   /// Return the byte offset for the next turn, or zero when published.
   #[wasm_bindgen(js_name=materialSlice)]
   pub fn material_slice(&mut self,slot:u32,edge:u32,data:&js_sys::Uint8Array,offset:u32)->JsResult<u32>{self.material_rows(slot,edge,data,offset)}
}
impl Renderer{
   #[cfg(target_arch="wasm32")]
   #[allow(clippy::too_many_arguments)]
   async fn assemble(canvas:Canvas,game:&Game,manifest_text:String,base:Vec<u8>,compact:bool,w:u32,h:u32,scale:f32,_fixed_products:Option<bool>,resolve_w:Option<u32>,resolve_h:Option<u32>,options:Option<String>,pipelines:Option<PipelineBatch>)->JsResult<Renderer>{
      let (plan,recipe,manifest)=Plan::new(Some(canvas),Basis::new(game),manifest_text,compact,w,h,scale,resolve_w.zip(resolve_h).map(|(rw,rh)|[rw,rh]),options).await?;
      let device=&plan.context.device;
      let scope=device.push_error_scope(w::ErrorFilter::Validation);
      // Pipelines created one by one compile in sequence, which can hold the
      // first visit for most of a minute. Build once to compile them all
      // together, then again to take the results.
      if let Some(batch)=&pipelines{
         batch.collect();
         drop(recipe.build(device));
         batch.compile().await;
         batch.replay();
      }
      let program=recipe.build(device);
      if let Some(batch)=&pipelines{batch.finish()}
      if let Some(failure)=scope.pop().await{return Err(err(failure))}
      let scope=device.push_error_scope(w::ErrorFilter::Validation);
      let source=Source{manifest,base,coarse:None};
      let contents=Contents::new(device,&plan.context.queue,&game.project,source,&plan.choice.render_budgets).map_err(err)?;
      if let Some(failure)=scope.pop().await{return Err(err(failure))}
      let mut renderer=plan.finish(game,program,contents).await?;
      renderer.pipelines=pipelines;
      Ok(renderer)
   }
}
/// The quality tier and the memory pools that suit the game and the card.
struct Choice{tier:crate::tier::Tier,render_budgets:crate::tier::RenderBudgets,asked:crate::tier::RenderBudgets,card:Option<crate::pools::Card>,source:&'static str,reason:&'static str,whole:bool}
/// The files that `Contents` come from.
struct Source{manifest:Manifest,base:Vec<u8>,
   /// The maps to start with, unless the host installs them later.
   coarse:Option<Vec<u8>>}
/// The level's geometry, materials and traced scene. They take longest to
/// create after the pipelines and need none of them, so the desktop player
/// creates them while the pipelines compile.
struct Contents{materials:Box<super::materials::Materials>,world:Resources,transport:Transport}
impl Contents{
   #[inline(never)]
   fn new(device:&Device,queue:&Queue,project:&world::Project,source:Source,budgets:&crate::tier::RenderBudgets)->Result<Box<Self>,String>{
      let Source{manifest,base,coarse}=source;
      let compact=budgets.tier.compact();
      let mut materials=super::materials::Materials::new(device,&manifest.materials,compact,budgets)?;
      let world=Resources::new(device,queue,project,manifest,base,budgets,None)?;
      let mut transport=Transport::new_for_tier(device,&world.manifest,budgets.tier,project.game.terrain(),&project.game.environment,Some(world::plugin::services::static_water_field(project,None)),world.trace(crate::lighting::TRACE_BASE)).with_reach_tables(device,project);
      if let Some(coarse)=coarse{
         materials.stream(device,queue,&coarse)?;
         transport.ingest_material_albedo(queue,&coarse);
      }
      Ok(Box::new(Self{materials,world,transport}))
   }
}
/// A renderer before its pipelines: the device, the configured surface and the
/// choices that follow from the game. `finish` joins the pipelines and the
/// contents, and creates what needs both.
struct Plan{context:Context,choice:Choice,resolve:Option<[u32;2]>,scale:f32,rtt:bool}
/// What a plan needs to know of the game. The game itself stays on its thread.
#[derive(Clone,Copy)]
struct Basis<'a>{project:&'a world::Project,
   /// Whether the game changes levels.
   switching:bool,
   /// Whether a camera draws into a texture in any of them. The surface
   /// pipelines know it from the start.
   rtt:bool,
   /// Whether the world is streamed, and a lamp can stand on its ground.
   streamed:bool,lamps:bool}
impl<'a> Basis<'a>{
   fn new(game:&'a Game)->Self{
      let any=|f:fn(&world::Project)->bool|f(&game.project)||f(game.run.whole_project());
      Self{project:&game.project,switching:game.run.active_level().is_some(),rtt:any(rtt::has_render_targets),streamed:game.run.stream_world().is_some(),lamps:lit_ground(&game.project,&game.run)}
   }
}
impl Plan{
   #[allow(clippy::too_many_arguments)]
   async fn new(canvas:Option<Canvas>,Basis{project,switching,rtt,streamed,lamps}:Basis<'_>,manifest_text:String,compact:bool,w:u32,h:u32,scale:f32,resolve:Option<[u32;2]>,options:Option<String>,#[cfg(not(target_arch="wasm32"))]attempt:&crate::backend::Attempt)->JsResult<(Self,Recipe,Manifest)>{
      let options=ConnectOptions::parse(options)?;
      use crate::{pools,tier::Tier};
      let named=match options.tier.as_deref(){
         Some("auto")=>None,
         None if !compact&&project.game.budgets.is_some()=>
            Some((Tier::from_render_tier(project.budgets().rendering.tier),"project","the project's budgets")),
         None=>Some((Tier::new(compact,None).map_err(err)?,"default",if compact{"the compact profile"}else{"the standard profile"})),
         name=>Some((Tier::new(compact,name).map_err(err)?,"player","asked for by the player")),
      };
      let manifest:Manifest=world::parse_json(&manifest_text).map_err(err)?;
      let context=connect_surface(canvas,w,h,&options,#[cfg(target_arch="wasm32")]&manifest.pages,#[cfg(not(target_arch="wasm32"))]attempt).await;
      #[cfg(not(target_arch="wasm32"))]
      let context=context.map_err(|e|attempt.blame(e));
      let context=context?;
      #[cfg(not(target_arch="wasm32"))]
      if let Some(reason)=crate::backend::unfit(context.device.adapter_info().backend){return Err(attempt.blame(reason))}
      #[cfg(not(target_arch="wasm32"))]
      let card=Some(context.probe.read());
      // The browser does not tell a page how much memory the card has.
      #[cfg(target_arch="wasm32")]
      let card:Option<pools::Card>=None;
      let limits=context.device.limits();
      let (tier,source,reason)=named.unwrap_or_else(||pools::choose(project,
         &card.unwrap_or(pools::Card::unknown(pools::Kind::Unknown)),limits.max_texture_dimension_2d));
      let compact=tier.compact();
      let mut asked=tier.resolve(project,limits.max_texture_dimension_2d);
      asked.geometry_budget=asked.geometry_budget.min(limits.max_buffer_size as usize);
      let mut render_budgets=pools::fit(&asked,card.as_ref());
      if options.whole_textures{
         render_budgets.texture_pool=usize::MAX/2;
         // The pool had cut the tile cache as well.
         let set=project.game.budgets.as_ref().and_then(|b|b.rendering.as_ref()).and_then(|r|r.virtual_cache_mib);
         if !compact{render_budgets.virtual_cache_bytes=set.map_or(tier.virtual_budget(),|v|(v as usize)<<20)}
      }
      let choice=Choice{tier,render_budgets,asked,card,source,reason,whole:options.whole_textures};
      let graph=project.game.gpu.as_ref();
      if let Some(g)=graph{g.check().map_err(err)?}
      let forward=ForwardFeatures::new(project,switching).for_profile(compact);
      let detail=!compact&&manifest.materials.iter().any(|m|m.detail_edge.is_some());
      let has_pres_sim=crate::gpu_sim::PresentationSim::has_eligible_models(&manifest.visuals,project);
      let has_native_deform=crate::plugin::global_render_registry().active_plugins(project).iter().any(|p|p.stages().contains(&crate::plugin::RenderStage::VertexDeform));
      // The compact profile never spreads light on screen, so it holds no target for it.
      let demand=opaque::Demand{baked:crate::baked::holds(&manifest.visuals),..Default::default()}.with_presentation_sim(has_pres_sim||has_native_deform).with_skin(!compact&&opaque::holds_skin(&manifest.visuals,project))
         .with_feedback(!compact&&manifest.materials.iter().any(|m|m.virtual_edge.is_some()))
         .with_indirect(!compact).with_glossy(!compact);
      let custom=custom_pipelines::CustomProjectPlan::from_project(project).map_err(err)?;
      let mut wanted=crate::surfaces::opening(&manifest,project);
      wanted.add(Kind::Clouds,cloudy(project,false));
      wanted.add(Kind::LitGround,lamps);
      let recipe=Recipe{#[cfg(not(target_arch="wasm32"))]broken:attempt.sabotaged(),format:context.config.format,models:!manifest.visuals.is_empty()||switching,graph:graph.cloned(),custom,demand,forward,detail,rtt,wanted,streamed,look:crate::particles::ParticleLook::of(project,detail)};
      Ok((Self{context,choice,resolve,scale,rtt},recipe,manifest))
   }
   async fn finish(self,game:&Game,program:Box<Programs>,contents:Box<Contents>,#[cfg(not(target_arch="wasm32"))]attempt:&crate::backend::Attempt)->JsResult<Renderer>{
      let device=self.context.device.clone();
      let scope=device.push_error_scope(w::ErrorFilter::Validation);
      #[cfg(not(target_arch="wasm32"))]
      let internal=device.push_error_scope(w::ErrorFilter::Internal);
      let renderer=self.join(game,program,contents)?;
      #[cfg(not(target_arch="wasm32"))]
      if let Some(failure)=internal.pop().await{return Err(attempt.blame(failure))}
      if let Some(failure)=scope.pop().await{
         #[cfg(not(target_arch="wasm32"))]
         attempt.blame(&failure);
         return Err(err(failure))
      }
      Ok(renderer)
   }
   /// Not a part of `finish`, so that its locals leave the stack before the
   /// renderer is handed on.
   #[inline(never)]
   fn join(self,game:&Game,#[cfg_attr(target_arch="wasm32",allow(unused_mut))]mut program:Box<Programs>,contents:Box<Contents>)->JsResult<Renderer>{
      let Self{context:Context{device,queue,output,config,device_info,clock,fault,output_mode,#[cfg(not(target_arch="wasm32"))]software:_,#[cfg(not(target_arch="wasm32"))]probe,#[cfg(not(target_arch="wasm32"))]present_modes,#[cfg(not(target_arch="wasm32"))]vsync},choice:Choice{tier,render_budgets,asked,card,source,reason,whole},resolve,scale,rtt}=self;
      let pools=crate::pools::Pools{asked,card,source,reason,watch:Default::default(),
         #[cfg(not(target_arch="wasm32"))]probe,#[cfg(not(target_arch="wasm32"))]polled:0.,resized:None};
      let compact=tier.compact();
      let switching=game.run.active_level().is_some();
      let possible=possible(&game.project,program.held(),switching,game.run.mentions("coat"));
      let max_dim=device.limits().max_texture_dimension_2d;
      let [rw,rh]=resolve_dims([config.width,config.height],resolve);
      let dim=tier_dims(rw,rh,scale,tier,max_dim);
      let shadow_size=render_budgets.sun_shadow;
      let uniform=empty(&device,"view",w::BufferUsages::UNIFORM|w::BufferUsages::COPY_DST|w::BufferUsages::COPY_SRC,std::mem::size_of::<Frame>());
      let closing=empty(&device,"view of the closing passes",w::BufferUsages::UNIFORM|w::BufferUsages::COPY_DST,std::mem::size_of::<Frame>());
      let shadow=crate::sun_pair::SunPair::new(&device,shadow_size);
      let noise=grain_map(&device,&queue);
      #[cfg_attr(target_arch="wasm32",allow(unused_mut))]
      let Contents{materials,world,mut transport}=*contents;
      #[cfg(not(target_arch="wasm32"))]
      settle_ray_queries(&device,&mut program,&mut transport);
      let fx=crate::particles::Effects::new(&device,&game.project,compact,&materials);
      let dome=super::dome::Dome::new(&device,&game.project.game,compact);
      let water_records_fallback=empty(&device,"water records fallback",w::BufferUsages::STORAGE|w::BufferUsages::COPY_DST,WATER_RECORDS_FALLBACK_BYTES);
      let exposure=views::exposure_buffer(&device);
      let custom_materials=super::materials::CustomMaterials::new(&device,&game.project);
      let steady=Box::new(Persistent{haze:crate::haze_shadow::HazeShadow::new(compact),decals:crate::decals::Decals::new(&game.project,compact),bends:crate::bends::authored(&game.project),rtt:rtt::RttAtlas::new(&device,&program,&game.project,compact,rtt),local:local_shadow::Atlas::new_with_edge(&device,&game.project,game.run.stream_world().as_deref(),tier,render_budgets.local_shadow_atlas,&program.blits),distant:distant_shadow::Distant::new(&device,shadow_size),medium:medium::Grid::new(&device,&game.project,tier.froxels()),clouds:crate::clouds::CloudSystem::new(&device,&queue,tier),lamps:crate::lamps::Lamps::new(&game.project,game.run.stream_world().as_deref()),dome,exposure,fx,uniform,closing,materials,custom_materials,shadow,transport,noise,world,stream:game.run.stream_world()});
      let targets=Targets::new(&device,&program,&steady,dim,false);
      let gpu_ctx=crate::plugin::GpuCtx{device:&device,queue:&queue,hdr_format:HDR,depth_format:DEPTH,extent:[targets.color.width,targets.color.height],frame_bind_group_layout:&program.plugin_frame_layout};
      let native_plugins=crate::plugin::global_render_registry().instantiate_active(&gpu_ctx,&game.project).map_err(err)?;
      let bind=SteadyBindings::new(&device,&program,&steady,Renderer::resolve_water_records(&native_plugins,&water_records_fallback));
      let exact=whole||output.is_none();
      let queue=crate::post::Post::new(&device,queue);
      Ok(Renderer{device,queue,output,config,overlay:None,debug_draw:Default::default(),film:None,lead:Default::default(),plugin_lead:Default::default(),survey:None,device_info,program,native_plugins,water_records_fallback,steady,bind,targets,journal:Journal::default(),grade:Default::default(),optics:None,resolve,requested_scale:scale,quality:quality::Quality::new(compact,false,&Default::default(),dim[1]as f32),frame:Default::default(),frames:0,generation:0,last_tick:0,shown_epoch:0,compact,tier,render_budgets,pools,fault,cpu:[0.;3],clock,light_frame:0,subs:vec![],ports:vec![],rtt_slots:std::array::from_fn(|_|None),bend_keys:Default::default(),viewmodel_clip:None,viewmodel_active:false,cells:Default::default(),
         #[cfg(any(test,feature="path-tracer"))]path:Default::default(),
         #[cfg(target_arch="wasm32")]live:None,
         #[cfg(target_arch="wasm32")]pipelines:None,
         reference:Default::default(),
         shadow_attribution:None,
         frozen_shadow_attribution:None,
         #[cfg(target_arch="wasm32")]presented:Default::default(),output_mode,
         presentation:Default::default(),reel:Default::default(),unlit:false,
         anti_aliasing:Default::default(),
         cluster_error_scale:1.,
         #[cfg(not(target_arch="wasm32"))]noting:false,
         #[cfg(not(target_arch="wasm32"))]present_modes,
         #[cfg(not(target_arch="wasm32"))]vsync,
         #[cfg(not(target_arch="wasm32"))]capture:None,
         #[cfg(not(target_arch="wasm32"))]opened:[0.;2],
         switching,possible,later:None,first:Kinds::default(),ahead:Default::default(),exact,behind:None})
   }
}
impl Renderer{
   pub(super) fn resolve_water_records<'a>(plugins:&'a [Box<dyn crate::plugin::RenderPluginInstance>],fallback:&'a Buffer)->&'a Buffer{
       plugins.iter().find_map(|p|p.water_records_buffer()).unwrap_or(fallback)
   }
   pub(super) fn water_records_buffer(&self)->&Buffer{
       Self::resolve_water_records(&self.native_plugins,&self.water_records_fallback)
   }
   fn background_rows(&mut self,data:&crate::shared::Packet,offset:u32)->JsResult<u32>{
       let (next,publish)=self.steady.dome.background_slice(&self.device,&self.queue,data,offset).map_err(err)?;
       if publish {self.bind.sky=SteadyBindings::sky_group(&self.device,&self.program,&self.steady);}
       Ok(next)
   }
   fn material_rows(&mut self,slot:u32,edge:u32,data:&crate::shared::Packet,offset:u32)->JsResult<u32>{
      let (next,rebind)=self.steady.materials.material_slice(&self.device,&self.queue,slot,edge,data,offset).map_err(err)?;
      if next==0{self.material_ready(rebind)}
      Ok(next)
   }
   pub(crate) fn active_shadow_attribution(&self)->Option<(&crate::shadow_attribution::ShadowAttribution,bool)>{
      if let Some(frozen)=&self.frozen_shadow_attribution{
         Some((frozen,true))
      }else{
         self.shadow_attribution.as_ref().map(|live|(live,false))
      }
   }
   #[cfg(not(target_arch="wasm32"))]
   pub fn vsync_modes(&self)->Vec<&'static str>{
       crate::scalability::Vsync::supported(&self.present_modes)
   }
   #[cfg(not(target_arch="wasm32"))]
   pub fn vsync_mode(&self)->&'static str{
       self.vsync.name()
   }
   #[cfg(not(target_arch="wasm32"))]
   pub fn set_vsync(&mut self,mode:&str)->Result<&'static str,&'static str>{
       let parsed=crate::scalability::Vsync::parse(mode).ok_or("Expected vsync on, adaptive or off")?;
       let present_mode=parsed.resolve(&self.present_modes).ok_or("VSync mode unavailable on this display")?;
       self.vsync=parsed;
       if self.config.present_mode!=present_mode{
           self.config.present_mode=present_mode;
           if let Some(output)=&self.output{output.configure(&self.device,&self.config);}
       }
       Ok(self.vsync.name())
   }
}
#[cfg(not(target_arch="wasm32"))]
impl Renderer{
   /// The named parts of the frames that `timings` gives.
   pub fn gpu_parts(&self)->Vec<crate::gpu_parts::Row>{self.clock.as_ref().map(|c|c.drain_parts()).unwrap_or_default()}
   /// Time all work of a frame and not only the passes with a timer. Whether this card can.
   pub fn measure_gpu(&mut self,on:bool)->bool{self.clock.as_mut().is_some_and(|c|c.measure(&self.device,on))}
}
#[wasm_bindgen]
impl Renderer{
   pub fn sky(&mut self,data:&[u8])->JsResult<()>{
       self.steady.dome.install(&self.queue,data).map_err(err)?;
       self.bind.sky=SteadyBindings::sky_group(&self.device,&self.program,&self.steady);
       Ok(())
   }
   #[wasm_bindgen(js_name=materialDemand)]
   pub fn material_demand(&self)->Vec<f32>{
       let mut scores=self.steady.world.visuals.as_ref().map(|v|v.material_demand().to_vec()).unwrap_or_default();
       if self.steady.decals.active>0{
           if scores.len()<art::material::MAX_LAYERS{
               scores.resize(art::material::MAX_LAYERS,0.);
           }
           self.steady.decals.accumulate_demand(self.frame.clip,&mut scores);
       }
       // A burst may start on any frame, and its sheet must be there on the first one.
       for &slot in self.steady.fx.sheet_layers(){
           if scores.len()<art::material::MAX_LAYERS{
               scores.resize(art::material::MAX_LAYERS,0.);
           }
           scores[slot as usize]=scores[slot as usize].max(0.25);
       }
       scores
   }
   #[wasm_bindgen(js_name=residentMaterials)]
   pub fn resident_materials(&self)->Vec<u32>{self.steady.materials.parameters.iter().map(|p|p[0] as u32).collect()}
   /// Per slot, the detail edge to load now, or zero. Empty while the texture
   /// pool holds every layer's detail, so each layer simply loads once.
   #[wasm_bindgen(js_name=materialGoals)]
   pub fn material_goals(&self)->Vec<u32>{self.steady.materials.detail_goals()}
   pub fn materials(&mut self,data:&[u8])->JsResult<()>{
      let rebind=self.steady.materials.stream(&self.device,&self.queue,data).map_err(err)?;
      self.steady.transport.ingest_material_albedo(&self.queue,data);
      self.material_ready(rebind);
      Ok(())
   }
   /// `materials` for a map that a decode worker prepared. The colours of traced light stay those
   /// of the coarse maps, as with the undecoded map, so a film shows the same with either.
   #[wasm_bindgen(js_name=filmMaterial)]
   pub fn film_material(&mut self,data:&[u8])->JsResult<()>{
      let rebind=self.steady.materials.stream(&self.device,&self.queue,data).map_err(err)?;
      self.material_ready(rebind);
      Ok(())
   }
   /// The tile cache now exists: bind it where the stand-in was.
   pub(crate) fn tiles_ready(&mut self){
      self.bind=SteadyBindings::new(&self.device,&self.program,&self.steady,self.water_records_buffer());
      self.targets.rebind_steady(&self.device,&self.program,&self.steady,self.bind.viewmodel_uniform());
      self.invalidate_live_inspector();
   }
   fn virtual_report(&self)->Value{
      let mut report=self.steady.materials.tiles.report();
      report["feedback"]=json!(self.program.signals.feedback);
      if !self.program.signals.feedback&&self.steady.materials.tiles.active(){
         report["reason"]=json!(if self.outgrown().is_some(){"The pipelines that ask for tiles are still compiling. Layers draw from the 512 array."}
            else{"The forward attachments have no room for tile feedback. Layers draw from the 512 array."});
      }
      report["timing"]=match self.clock.as_ref().and_then(|c|c.lighting(6)){
         Some((frame,ms))=>json!({"frame":frame,"gatherMs":ms,"source":"timestamp-query"}),
         None=>json!({"unavailable":"No completed timestamp batch for an interactive frame."}),
      };
      report
   }
   /// Virtual pages the camera needs, five numbers each: slot, level,
   /// column, row and a mask of the page's tiles.
   #[wasm_bindgen(js_name=virtualRequests)]
   pub fn virtual_requests(&mut self)->Vec<u32>{
      if !self.program.signals.feedback&&!self.steady.materials.has_translucent_virtual_demand(){return vec![]}
      // A film asks after the GPU has finished, so the last draw counts too.
      if self.film.is_some()&&self.steady.materials.virtual_frame(&self.device,&self.queue){self.tiles_ready()}
      self.steady.materials.virtual_requests()
   }
   /// Look for the virtual tiles of a new place. Draw it with `tilesOnly` until `tilesFound`.
   #[wasm_bindgen(js_name=seekTiles)]
   pub fn seek_tiles(&mut self){self.steady.materials.tiles.seek();}
   /// Nothing while the pipelines that ask for tiles are still compiling.
   #[wasm_bindgen(js_name=tilesFound)]
   pub fn tiles_found(&self)->Option<bool>{
      let tiles=&self.steady.materials.tiles;
      if !tiles.active(){return Some(true)}
      if self.program.signals.feedback{return Some(tiles.found())}
      self.outgrown().is_none().then_some(true)
   }
   /// For a picture that must not depend on the one before it: forget the
   /// streamed cells that its first view doesn't ask for. The later frames of
   /// a `clip` show the tiles that arrived by then, so it starts without any.
   /// A still waits for all of its tiles and keeps the ones that are here.
   #[wasm_bindgen(js_name=freshCapture)]
   pub fn fresh_capture(&mut self,clip:bool)->JsResult<()>{
      self.cells.narrow();
      if clip&&self.steady.materials.empty_tiles(&self.device,&self.steady.world.manifest.materials).map_err(err)?{self.tiles_ready()}
      Ok(())
   }
   /// Block format code the decoder must prepare pages in.
   #[wasm_bindgen(js_name=virtualFormat)]
   pub fn virtual_format(&self)->u32{art::material::tiled::format_code(self.steady.materials.tiles.format)}
   /// Whether the next frame's upload has room for another prepared page.
   #[wasm_bindgen(js_name=virtualRoom)]
   pub fn virtual_room(&self)->bool{self.steady.materials.virtual_room()}
   /// A page prepared by `prepare_virtual_page`. Tiles upload over the next frames.
   #[wasm_bindgen(js_name=virtualTiles)]
   pub fn virtual_tiles(&mut self,slot:u32,data:&[u8])->JsResult<u32>{
      self.steady.materials.virtual_receive(slot,data).map(|n|n as u32).map_err(err)
   }
   fn material_ready(&mut self,rebind:bool){
      if rebind {
         self.bind=SteadyBindings::new(&self.device,&self.program,&self.steady,self.water_records_buffer());
         self.targets.rebind_steady(&self.device,&self.program,&self.steady,self.bind.viewmodel_uniform());
      }
      self.steady.local.plan.clear();self.steady.distant.invalidate();self.invalidate_live_inspector();
   }
   pub fn page(&mut self,id:u32,data:&[u8])->JsResult<()>{
      self.steady.world.install(&self.queue,id,data).map_err(err)?;
      self.page_ready(id);
      Ok(())
   }
   /// Sends the values of all materials to the GPU. When more of them are in the picture than
   /// ever before, their buffer grows, and all that bound the old one binds the new one.
   pub(crate) fn upload_material_values(&mut self){
      if !self.steady.custom_materials.upload(&self.device,&self.queue){return}
      self.bind=SteadyBindings::new(&self.device,&self.program,&self.steady,self.water_records_buffer());
      self.targets.rebind_steady(&self.device,&self.program,&self.steady,self.bind.viewmodel_uniform());
      self.rebind_subs();
      self.invalidate_live_inspector();
   }
   fn page_ready(&mut self,id:u32){
      // A page of clusters shows in the next cut, which the sun's casters
      // follow at their own pace. Lamps cast from what is always resident.
      if !self.steady.world.clusters(id){self.steady.local.plan.clear();self.steady.distant.invalidate();}
   }
   /// Select the display resolve for the next draw, independently of render
   /// scale and the temporal setting on individual render-to-texture cameras.
   /// Unrecognized values leave the current preference unchanged.
   #[wasm_bindgen(js_name=setAntiAliasing)]
   pub fn set_anti_aliasing(&mut self,mode:&str)->bool{
       let Some(mode)=quality::AntiAliasing::parse(mode) else{return false};
       self.anti_aliasing=mode;
       true
   }
   pub fn resize(&mut self,w:u32,h:u32,scale:f32,resolve_w:Option<u32>,resolve_h:Option<u32>){
       if self.film.is_some(){return}
       let max_dim=self.device.limits().max_texture_dimension_2d;
       let display=display_dims(w,h,max_dim);
       self.requested_scale=scale;
       self.resolve=resolve_w.zip(resolve_h).map(|(rw,rh)|[rw,rh]);
       let [rw,rh]=resolve_dims(display,self.resolve);
       let value=tier_dims(rw,rh,scale,self.tier,max_dim);
       if display[0]!=self.config.width||display[1]!=self.config.height{
          self.config.width=display[0];self.config.height=display[1];
          if let Some(output)=&self.output{output.configure(&self.device,&self.config);}
       }
       // A split layout is sized per view by the next draw.
       if value==self.targets.dimensions()||!self.ports.is_empty(){return}
       self.targets=Targets::new(&self.device,&self.program,&self.steady,value,self.frame.uses_lens());
       self.resize_native_plugins();
       #[cfg(target_arch="wasm32")]{self.live=None;}
       self.generation=0;
       self.viewmodel_clip=None;
   }
   // The live inspector is a browser diagnostic. The desktop player has none.
   #[cfg(not(target_arch="wasm32"))]
   pub(crate) fn invalidate_live_inspector(&mut self){}
   pub fn instrument(&mut self,enabled:bool){if let Some(c)=&mut self.clock{c.instrument(enabled)}}
   pub fn span_width(&self)->u32{crate::timing::Timer::span_width()}
   pub fn pass_spans(&self)->Vec<f64>{self.clock.as_ref().map(|c|c.layout()).unwrap_or_default()}
   pub fn frame_graph(&self)->String{self.describe_frame()}
   pub fn frame_number(&self)->u32{self.frames}
   pub fn cpu(&self)->Vec<f32>{self.cpu.to_vec()}
   pub fn timings(&self)->Vec<f32>{self.clock.as_ref().map(|c|c.drain()).unwrap_or_default()}
   pub fn requests(&self)->Vec<u32>{self.steady.world.pending_pages()}
   pub fn report(&self)->String{self.report_impl(false)}
   /// Automatic web telemetry must not serialize every emitter and light on the draw thread.
   #[wasm_bindgen(js_name=frameReport)]
   pub fn frame_report(&self)->String{self.report_impl(true)}
   fn report_impl(&self,bounded:bool)->String{
       let r=&self.steady;let f=*self.frame;
       let (lights,omitted)=if bounded{r.lamps.report_limited(32)}else{(r.lamps.report(),0)};
       let effects=if bounded{r.fx.frame_report(self.clock.as_ref())}else{r.fx.report(self.clock.as_ref())};
       let mut allocations=Vec::new();
       let cache=r.distant.static_bytes();
       let bytes=self.non_cache_bytes(Some(&mut allocations))+cache;
       allocations.push(json!({"id":"sunStaticCache","bytes":cache}));
       let mut report=json!({"forwardFeatures":self.program.forward.report(),"graphics":self.targets.custom.report(&self.program.graph,self.clock.as_ref()),
          "atmosphere":{"optics":r.dome.optics_report(&f),"lighting":r.medium.report(&f,self.clock.as_ref()),"clouds":r.clouds.report(&f,&self.targets.clouds,&r.dome,self.clock.as_ref()),"volumes":f.air_counts[0],"gas":r.world.gas.as_ref().map(|g|g.report()),"snow":f.storm.x,"lightning":f.storm.y,"wetness":f.storm.z,"snowCover":f.storm.w},
          "interface":self.overlay.as_ref().map(|r|{
              let mut info=r.report();if let Some((frame,ms))=self.clock.as_ref().and_then(|c|c.ui()){
                info["timing"]=json!({"frame":frame,"gpu":ms,"unit":"ms","source":"timestamp-query"});
              }info
          }),"device":self.device_info,"profile":self.tier.name(),"frame":self.frames,
          "grade":self.grade,"optics":self.optics,"exposureMultiplier":f.grade.y*self.grade.stops.exp2(),"jitter":f.lens.to_array(),"grid":[f.grid0.to_array(),f.grid1.to_array(),f.grid2.to_array()],"spacingY":[f.grid_params.x,f.grid_params.y,f.grid_params.z],"exposure":f.grade.y,"reset":f.settings[1],"tick":self.last_tick,"memoryEstimate":bytes,"sky":{"background":r.dome.background_state(),"width":r.dome.width,"resident":r.dome.ready,"bytes":r.dome.bytes,"cloudSkyBytes":r.dome.cloud_sky_bytes(),"mode":if r.dome.filtered{"ggx"}else if r.dome.ready{"box"}else if f.sky.x>0.5{"constant"}else{"procedural"},"diffuseBands":if r.dome.filtered||(f.cloud_ctrl[3]&2)!=0{3}else{0}},"allocations":allocations,"terrainLayers":{"slotsPlusOne":f.ground_layers,"repeatsPerMeter":f.ground_rates,"meanLinearRgb":f.ground_albedo.map(|v|v.truncate().to_array())},"materialBytes":r.materials.bytes,"materialDetail":r.materials.detail_report(),"inheritedMaterials":r.materials.inherited,"materials":r.materials.parameters.iter().map(|q|q[0]as u32).collect::<Vec<_>>(),
          "internal":self.targets.dimensions(),"display":[self.config.width,self.config.height],"effects":effects,"geometry":if bounded{r.world.frame_report()}else{r.world.report()},"lighting":r.transport.summary(),"localLights":lights,"cellLights":r.lamps.cells_report(),
          "pluginLights":Value::Null,"localShadows":r.local.report(self.clock.as_ref()),
          "matrix":f.clip.to_cols_array(),"sun":f.sun.to_array(),"target":f.view.to_array(),"eye":f.eye.to_array(),
          "mode":f.settings[3],"debug":f.settings[2]});
       // The path can change after connect: the probe pipeline and structures may fail.
       #[cfg(not(target_arch="wasm32"))]
       ray_query_report(&self.device,&mut report["device"]);
        // A separate member keeps the literal above inside the macro's depth.
        if omitted!=0{report["omittedLights"]=json!(omitted);}
        report["nativePlugins"]=self.native_plugins_report();
        report["gridShift"]=json!(f.grid_shift.map(|v|v.map(|n|n&0xFFFF)));
        report["geometry"]["presentationSim"]=r.world.visuals.as_ref().map_or_else(crate::gpu_sim::PresentationSim::empty_report,|v|v.presentation_sim_report());
        report["shading"]=self.shading_report();
       report["viewmodel"]=json!({
           "active":self.viewmodel_active,
           "depthBytes":self.targets.viewmodel_depth.as_ref().map_or(0,|d|d.bytes),
       });
       report["tier"]=self.render_budgets.report();
       report["tier"]["source"]=json!(self.pools.source);report["tier"]["reason"]=json!(self.pools.reason);
       report["memoryPools"]=self.pools_report(bytes);
       report["virtualTexture"]=self.virtual_report();
       report["renderTargets"]=self.rtt_report();
       report["customMaterials"]=self.program.custom.report(self.program.surface.custom_resolve_ready());
       report["output"]=self.output_mode.status(&self.config,self.clock.as_ref());
       #[cfg(not(target_arch="wasm32"))]
       {
           report["output"]["vsync"]=json!({"mode":self.vsync.name(),"presentMode":format!("{:?}",self.config.present_mode),"modes":self.vsync_modes()});
       }
       #[cfg(target_arch="wasm32")]
       {
           report["output"]["vsync"]=json!({"mode":"on","presentMode":"Fifo","modes":["on"]});
       }
       let proxy_mesh_tracing=self.quality.has(quality::MESH_TRACING)&&r.transport.traced.tree>0;
       let shadow_modes=r.local.plan.shadow_modes_report(proxy_mesh_tracing);
       report["localShadows"]["shadowModes"]=shadow_modes.clone();
       report["localLightShadowModes"]=shadow_modes;
       report["sunCascadeRefresh"]=r.distant.refresh_report();
       if let Some((attr,frozen))=self.active_shadow_attribution(){
           report["sunShadowAttribution"]=attr.to_json(frozen);
       }
       report["scalableTargetBytes"]=json!(self.targets.scalable_bytes()+
           self.subs.iter().map(views::Sub::scalable_bytes).sum::<usize>());
       let (vis_opaque,inst_opaque,static_opaque)=r.world.opaque_triangles();
       let opaque_triangles=vis_opaque+inst_opaque+static_opaque;
       let transparent_triangles=r.world.transparent_triangles();
       let [iw,ih,_,_]=self.targets.dimensions();
       let internal_pixels=u64::from(iw)*u64::from(ih);
       report["opaqueTriangles"]=json!(opaque_triangles);
       report["overdraw"]=json!({
           "opaqueTriangles":opaque_triangles,
           "opaqueBreakdown":{"visuals":vis_opaque,"instanced":inst_opaque,"staticResident":static_opaque},
           "transparentTriangles":transparent_triangles,
           "opaqueDraws":r.world.opaque_draws(),
           "transparentDraws":r.world.transparent_draws(),
           "internalPixels":internal_pixels,
           "opaqueTrianglesPerPixel":if internal_pixels>0{opaque_triangles as f64/internal_pixels as f64}else{0.0},
           "depthPrepass":self.journal.has_depth_prepass(),
           "note":"Submitted triangle density and depth-prepass state without GPU readback; use view.diagnose cost buffer for exact per-pixel raster overdraw."
       });
       report["timing"]=match &self.clock{
           Some(clock)=>clock.report(),
           None=>json!({"unavailable":"GPU timestamp queries unavailable on this adapter."}),
       };
       report["notices"]=json!(crate::notices::notices(&report));
       report.to_string()
   }
   pub fn matrix(&self)->Vec<f32>{self.frame.clip.to_cols_array().to_vec()}
pub fn draw(&mut self,game:&Game,options:&str)->JsResult<bool>{self.draw_beside(game,options,&mut||{})}
}
impl Renderer{
/// `draw`, which also calls `meanwhile` on this thread while others work out the models. A draw that
/// ends before that does not call it.
pub fn draw_beside(&mut self,game:&Game,options:&str,meanwhile:&mut dyn FnMut())->JsResult<bool>{
      if let Some(reason)=self.fault.lock().unwrap().as_ref(){return Err(err(reason))}
      #[cfg(not(target_arch="wasm32"))]
      self.follow_memory();
      #[cfg(not(target_arch="wasm32"))]
      if self.steady.world.fit_pool(&self.queue){
          self.pools.resized=Some(self.frames+1);
          let vm_u=self.bind.viewmodel_uniform();
          self.targets.rebind_models(&self.device,&self.program,&self.steady,vm_u);
          for sub in &mut self.subs{sub.rebind_models(&self.device,&self.program,&self.steady,vm_u);}
          self.invalidate_live_inspector();
      }
      let mut camera:Camera=world::parse_json(options).map_err(err)?;
      world::Lens::validate_probe_target(camera.probe_target).map_err(err)?;
      // A headset frame has no depth of field or motion blur, and its 2D
      // interface runs without being drawn.
      let stereo=!camera.stereo.is_empty();
      if stereo&&(!camera.views.is_empty()||self.film.is_some()){return Err(err("stereo replaces views and needs a live presentation"))}
      let viewmodel_mat=if !stereo&&camera.views.is_empty()&&self.film.is_none(){
          if let Some(lp)=camera.look_preview{
              let (new_target,q)=lp.apply(camera.eye,camera.target).map_err(err)?;
              camera.target=new_target;
              (lp.viewmodel&&q!=Quat::IDENTITY).then(||crate::presentation_preview::LookPreview::pivot_matrix(camera.eye,q))
          }else{None}
      }else{None};
      let (xr_rig,mut lenses)=if stereo{
          camera.optics=None;
          let rig=crate::stereo::Rig::from_camera(camera.eye,camera.target,camera.stereo[0].floor_offset).map_err(err)?;
          let lenses=rig.place(&camera.stereo,camera.eye,camera.target).map_err(err)?;
          (Some(rig),lenses)
      }else{(None,std::mem::take(&mut camera.views))};
      let xr_actors=if let (Some(rig),Some(hands))=(xr_rig.as_ref(),camera.xr_hands.as_ref()){
          crate::presentation_preview::resolve_xr_hands(rig,&game.project,&game.run.state,hands).map_err(err)?
      }else{Default::default()};
      let preview=crate::presentation_preview::PresentationPreview{viewmodel_mat,actors:xr_actors};
      world::validate_viewmodel(camera.viewmodel_fov,camera.viewmodel_near_meters).map_err(err)?;
      for lens in &mut lenses{
          if lens.near_meters.is_none(){lens.near_meters=camera.near_meters;}
          if lens.far_meters.is_none(){lens.far_meters=camera.far_meters;}
          if stereo{
              if lens.viewmodel.is_none(){lens.viewmodel=camera.viewmodel;}
              if lens.viewmodel_fov.is_none(){lens.viewmodel_fov=camera.viewmodel_fov;}
              if lens.viewmodel_near_meters.is_none(){lens.viewmodel_near_meters=camera.viewmodel_near_meters;}
          }
      }
      if let Some(first)=lenses.first(){
          camera.eye=first.eye;camera.target=first.target;camera.fov=first.vertical();camera.roll=first.roll;camera.up=None;
      }
      if camera.cluster_error.is_some_and(|v|!(0.0..=1e6).contains(&v)){return Err(err("clusterError must be in 0..1000000 pixels"))}
      if camera.cluster_error_scale.is_some_and(|v|!(1.0..=16.0).contains(&v)){return Err(err("clusterErrorScale must be in 1..16"))}
      // The local shadow atlas changes size only here, before any view of
      // this frame binds it. Later views rebuild their groups by stamp.
      if self.steady.local.resize(&self.device,&self.queue){
          self.bind=SteadyBindings::new(&self.device,&self.program,&self.steady,self.water_records_buffer());
          self.targets.rebind_steady(&self.device,&self.program,&self.steady,self.bind.viewmodel_uniform());
          self.invalidate_live_inspector();
      }
      // A requested change smaller than a pixel at one resolution can move
      // several pixels at another. Resize compares the final integer targets.
      let offline=self.film.is_some();
      let requested=camera.scale.unwrap_or(if offline {1.} else {self.requested_scale});
      if !lenses.is_empty()||!self.ports.is_empty(){
          self.arrange(&game.project,&lenses,requested).map_err(err)?;
          self.requested_scale=requested;
      }else if requested!=self.requested_scale&&!offline{
          let (rw,rh)=self.resolve.map_or((None,None),|[x,y]|(Some(x),Some(y)));
          self.resize(self.config.width,self.config.height,requested,rw,rh);
      }
      if offline && !camera.film_lights.is_empty() && camera.lights.is_some() {
          return Err(err("film lights require a scene without presentation overrides"));
      }
      let grade=camera.grade.or(game.project.game.environment.grade).unwrap_or_default();
      grade.validate().map_err(err)?;
      let planes=crate::lens::planes(camera.clip,camera.film_clip,offline,!lenses.is_empty()).map_err(err)?;
      let (near,far,directed_clip)=if let Some([n,z])=planes {
          (n,z,true)
      } else {
          let near_opt=lenses.first().and_then(|l|l.near_meters).or(camera.near_meters);
          let far_opt=lenses.first().and_then(|l|l.far_meters).or(camera.far_meters);
          let (n,z)=world::validate_clip_planes(near_opt,far_opt).map_err(err)?;
          (n,z,near_opt.is_some()||far_opt.is_some())
      };
      if offline&&requested!=1.{return Err(err("offline rendering requires scale=1"))}
      let hidden=offline||camera.tiles_only||camera.settle||self.lead.advancing()||self.plugin_lead.advancing();
      // A window has few images and gives one back only once it has left the screen, which is long
      // into the picture before this. So a picture asks for it last, when all else is handed over.
      // Else the graphics card would run out of work while the image is still shown.
      #[cfg(target_arch="wasm32")]
      let late=false;
      #[cfg(not(target_arch="wasm32"))]
      let late=!hidden&&camera.debug==0&&lenses.len()<2&&self.ports.is_empty()&&self.output.is_some()&&self.presentation.late();
      #[cfg(not(target_arch="wasm32"))]
      if late&&!self.presentation.begin(&self.device,&self.config){return Ok(false)}
      #[allow(unused_mut)]
      let mut tex=if hidden||late{None}else{Some(match self.presentation.acquire(self.output.as_ref(),&self.device,&self.config)?{Some(t)=>t,None=>return Ok(false)})};
      #[allow(unused_mut)]
      let mut display=tex.as_ref().map(|tex|tex.texture().create_view(&Default::default()));
      let eye=Vec3::from_array(camera.eye);let focus=Vec3::from_array(camera.target);
      let size=self.targets.dimensions();let width=size[0]as f32;let height=size[1]as f32;
      let dir=(focus-eye).normalize_or(Vec3::NEG_Z);
      let view=if let Some(axis)=camera.film_up {
          // filmUp includes the authored roll. Reproject at player precision
          // so a precision-dependent pole decision cannot enter the image.
          let up=Vec3::from_array(axis);
          let side=dir.cross(up);
          if !offline||!side.is_finite()||!(0.9..=1.1).contains(&side.length_squared()) {
              return Err(err("filmUp requires a resolved offline horizon"));
          }
          Mat4::look_to_rh(eye,dir,side.normalize().cross(dir))
      } else {
          let up=world::upright(camera.up,dir);
          Mat4::from_rotation_z(-camera.roll)*Mat4::look_to_rh(eye,dir,up)
      };
      let fov=camera.fov.clamp(5.,155.).to_radians();
      let proj=crate::lens::perspective_reverse_z(fov,width/height,near,far);
      let px=height/(2.*(fov*0.5).tan());
      // A headset pose or an off-axis frustum replaces the look-at camera.
      let (view,proj,px)=match lenses.first().filter(|l|l.orientation.is_some()||l.tangents.is_some()){
          Some(lens)=>{let o=lens.optic(width,height);(o.view,o.proj,o.px)}
          None=>(view,proj,px),
      };
      let ticks=game.run.state.tick;
      // A streamed world moves its origin. That is no jump: what the last frame left moves along.
      let origin=Vec3::from_array(game.run.frame_shift()).extend(0.);
      let moved=(origin-self.frame.origin).truncate().extend(0.);
      // As far as `prepare_cells` draws.
      let shown=game.run.stream_region().map_or(0.,|r|((r.world.stream.far.cells+16)*r.world.size()) as f32);
      let last=crate::lens::settle(&self.frame,origin);
      let delta=last.eye.truncate().distance(eye);
      let env=&game.project.game.environment;
      let mut weather_state=game.run.state.play.as_ref().and_then(|g|g.weather.clone()).unwrap_or_else(||env.into());
      if let Some(v)=camera.sun{weather_state.sun=v}
      if let Some(v)=camera.strength{weather_state.sun_strength=v}
      if let Some(v)=camera.fog{weather_state.fog=v}
      if let Some(v)=camera.clouds{weather_state.clouds=v}
      if let Some(v)=camera.rain{weather_state.rain=v}
      if let Some(v)=camera.wind{weather_state.wind=v}
      let sky=self.steady.dome.illuminate(&self.queue,env,&weather_state,eye-origin.truncate(),camera.seconds,offline);
      let exposure=if offline||camera.grade.is_some()||env.grade.is_some(){
          weather_state.exposure
      }else{weather_state.exposure*sky.exposure_gain};
      // A film motion pair has just reconstructed its exact predecessor.
      // Gameplay time, camera distance and lighting may change arbitrarily
      // within that shot. Explicit cuts and all real-time resets still win.
      let pair=offline&&camera.film_previous;
      let cut=camera.cut||camera.debug!=last.settings[2]||camera.clear_gi||!pair&&(ticks<self.last_tick||sky.discontinuity(&last));
      // The display's old history may have no jitter or prior temporal
      // accumulation. Reset all display views without cutting authored RTTs.
      let display_cut=cut||(!offline&&self.anti_aliasing!=self.quality.anti_aliasing);
      let reset=display_cut||lenses.first().is_some_and(|l|l.cut)||self.generation==0||!pair&&delta>jump_limit(eye.distance(focus));
      // A shadow map is drawn for places, so it can't be kept when the origin moves.
      let stale=reset||moved!=Vec4::ZERO;
      if camera.clear_gi||ticks<self.last_tick||sky.discontinuity(&last){self.light_frame=0}
      if reset{self.generation=0}
      // Jitter, reconstruction and diagnostics must describe the pixels
      // actually drawn, including a tier limit or bounded supersampling.
      let render_scale=if offline {1.} else {target_scale(size)};
      let jitter_phases=quality::tsr_jitter_phases(render_scale);
      let jitter=if offline{Vec2::from_array(camera.film_shift)*vec2(2./width,2./height)}
          else if self.anti_aliasing.temporal()&&camera.jitter&&camera.debug==0{halton(self.generation%jitter_phases+1)*vec2(2./width,2./height)}else{Vec2::ZERO};
      let clip=tr(jitter.x,jitter.y,0.)*proj*view;
      let look=proj*view;
      let t=game.project.game.terrain();
      let sun=sky.sun;
      let sun_position=sun.truncate();
      // Sun cascades and probes are drawn once for every view.
      let (anchor,near_size)=crate::lens::anchor(focus,(eye.distance(focus)*0.895).clamp(18.,56.),&lenses);
      let shadows=self.steady.shadow[0].width;
      let center=anchor;
      let weather=vec4(weather_state.wind,weather_state.clouds,weather_state.rain,env.water_y+origin.y);
      let quality=quality::Quality::new(self.compact,offline,&camera.shading,height).with_anti_aliasing(self.anti_aliasing);
      self.cluster_error_scale=if offline{1.}else{camera.cluster_error_scale.unwrap_or(1.)};
      // A tier without lens effects renders as a game with no camera lens.
      let tier_lens=!offline&&self.tier.lens_effects();
      let lens_optics=if tier_lens{camera.optics}else{None};
      let dof_lens=if quality.depth_of_field{lens_optics}else{None};
      let resolve_height=self.targets.dimensions()[3] as f32;
      let optics=match dof_lens{
          Some(o)=>o.compile(camera.fov.clamp(5.,155.),resolve_height).map_err(err)?,
          None=>Vec4::ZERO,
      };
      self.steady.transport.layout=crate::lighting::clusters::Layout::for_view(self.compact,quality.has(quality::LIGHT_CLUSTERS),quality.extended_light_grid);
      if !offline && let Some(output)=&self.output{self.output_mode.refresh(output);}
      let mut display_params=grade.compile().with_headroom(if offline{0.}else{self.output_mode.headroom(stereo)}).params;
      if offline{display_params[4].z=0.;}
      else if !quality.bloom{display_params[3].z=0.;}
      let (inv_clip,camera_dir)=crate::lens::inverse_clip_reverse_z(view,proj,jitter,eye,near,far);
      let clip_changed=(last.clip_planes.x-near).abs()>1e-6||(last.clip_planes.y-far).abs()>1e-4;
      let mut f=Frame{
          display:display_params,optics,
          exposure_ctrl:grade.auto_exposure_params(),
          prev_eye:if reset{eye.extend(0.)}else{last.eye.truncate().extend(last.air_counts[2] as f32)},air_reach:vec4(0.,last.air_reach.x,0.,0.),
          motion_ctrl:if !tier_lens||stereo||!quality.motion_blur{Vec4::ZERO}else{grade.motion_blur_params(lens_optics)}.with_w(settling(self.generation,jitter_phases)),
          shading:[quality.features,0,quality.mesh_lamp_visits,quality.proxy_lamp_visits],refraction:Vec4::from_array(quality.refraction),occlusion:Vec4::from_array(quality.occlusion),occlusion_range:Vec4::from_array(quality.occlusion_range),
          clip,previous:if reset{clip}else{last.clip},
          inv_clip,
          sun_near:shadow_matrix(center,sun_position,near_size,shadows),
          sun_far:shadow_matrix(center,sun_position,148.,shadows),
          eye:eye.extend(camera.seconds),view:focus.extend(if reset{camera.seconds}else{last.eye.w}),sun,weather,
          grade:vec4(camera.fog.unwrap_or(weather_state.fog),camera.exposure.unwrap_or(exposure),near_size/shadows as f32,148./shadows as f32),
          screen:vec4(width,height,size[2]as f32,size[3]as f32),lens:vec4(px,jitter.x,jitter.y,render_scale),
          grid_params:vec4(0.,0.,0.,self.surface_white()),
          counts:[self.steady.world.ranges.len()as u32,0,0,self.light_frame],
          land:linear(to_rgb(&t.turf)).extend(t.legacy()as u32 as f32),
          trail:linear(to_rgb(&t.trail)).extend((t.form==world::Landform::Void&&game.run.stream_region().is_none())as u32 as f32),
          lake:linear(to_rgb(&t.water_color)).extend(match t.water{world::Water::Dry=>0.,world::Water::River=>1.,world::Water::Sea=>2.}),
          sky:env.sky.as_ref().map_or(Vec4::ZERO,|s|vec4(if self.steady.dome.ready{2.}else{1.},s.yaw/TAU,s.ambient,self.steady.dome.filtered as u32 as f32)),
          sky_diffuse:self.steady.dome.diffuse,
          zenith:env.sky.as_ref().map_or(Vec4::ONE,|s|(linear(to_rgb(&s.tint))*s.brightness).extend(1.)),
          mask:camera.mask,settings:[self.compact as u32,reset as u32,camera.debug,camera.gi],
          // The previous depth pyramid cannot occlude after a clip change.
          aux:vec4(if offline{-1.}else{camera.focus},(offline||clip_changed||delta>0.25||focus.distance(last.view.truncate())>0.35)as u32 as f32,last.lens.y,last.lens.z),
          clip_planes:vec4(near,far,near.recip(),far.recip()),
          camera_dir:camera_dir.extend(directed_clip as u32 as f32),origin:origin.truncate().extend(shown),
          ..Default::default()
      };
      sky.bind(&mut f);
      f.aerial.z+=origin.y;
      f.atmosphere(env,&weather_state);
      // The environment gives its places in the frame that the level opened in.
      for cell in &mut f.air[..f.air_counts[0]as usize]{cell.center+=origin}
      let cloud_spec=crate::clouds::CloudSystem::setup_frame(&mut f,env,&weather_state,center,sun_position,self.frames,offline,self.steady.clouds.shadow_size());
      let clouds_changed=if cloud_spec.active{
          #[cfg(not(target_arch="wasm32"))]
          self.admit_clouds()?;
          self.steady.clouds.ensure_active(&self.device,&self.queue,&self.program.clouds,&self.steady.uniform,&mut self.steady.dome,&self.program.tile,cloud_spec.seed,cloud_spec.sky_coupled)
      }else{
          self.steady.clouds.sync_sky_coupling(false)
      };
      if clouds_changed||(cloud_spec.active&&!self.targets.clouds.active()){
          self.bind=SteadyBindings::new(&self.device,&self.program,&self.steady,self.water_records_buffer());
          self.targets.rebind_steady(&self.device,&self.program,&self.steady,self.bind.viewmodel_uniform());
          self.rebind_subs();
          self.invalidate_live_inspector();
      }
      self.steady.materials.terrain(&mut f,t,&game.project).map_err(err)?;
      self.program.graph.targets(&game.project.scene,&game.run.state,camera.alpha.clamp(0.,1.),&mut f);
      // World-anchored interface nodes follow one camera. With several views
      // none is projected, so no marker lands in another player's view.
      let interface_clip=if self.ports.is_empty(){proj*view}else{Mat4::ZERO};
      let cam_view=view;
      let vm_enabled_0=crate::lens::viewmodel_enabled(0,lenses.first().and_then(|l|l.viewmodel),camera.viewmodel,stereo);
      let vm_fov_0=lenses.first().and_then(|l|l.viewmodel_fov).or(camera.viewmodel_fov);
      let vm_near_opt_0=lenses.first().and_then(|l|l.viewmodel_near_meters).or(camera.viewmodel_near_meters);
      let vm_tangents_0=lenses.first().and_then(|l|l.tangents);
      let (vm_proj_0,vm_px_0,vm_near_0,vm_far_0)=crate::lens::viewmodel_projection(camera.fov,vm_tangents_0,vm_fov_0,vm_near_opt_0,width,height);
      let mut vm_sights=Vec::with_capacity(1+self.subs.len());
      if vm_enabled_0{
          vm_sights.push(View{eye,clip:tr(jitter.x,jitter.y,0.)*vm_proj_0*cam_view,px:vm_px_0,compact:self.compact});
      }
      for (n,(lens,sub)) in lenses.iter().skip(1).zip(&self.subs).enumerate(){
          if crate::lens::viewmodel_enabled(n+1,lens.viewmodel,camera.viewmodel,stereo){
              let sub_size=sub.dimensions();
              let optic=lens.optic(sub_size[0]as f32,sub_size[1]as f32);
              let (vp,vpx,_,_)=crate::lens::viewmodel_projection(lens.vertical(),lens.tangents,lens.viewmodel_fov,lens.viewmodel_near_meters,sub_size[0]as f32,sub_size[1]as f32);
              vm_sights.push(View{eye:Vec3::from_array(lens.eye),clip:vp*optic.view,px:vpx,compact:self.compact});
          }
      }
      let alpha=camera.alpha.clamp(0.,1.);
      let due_rtt=self.plan_rtt(game,&camera,alpha,cut).map_err(err)?;
      let rtt_views:Vec<View>=due_rtt.iter().map(|p|p.view).collect();
      let view=View{eye,clip,px,compact:self.compact};
      let sights=self.sights(view,&lenses,&rtt_views);
      self.foresee_lamps(game,camera.lights.as_deref(),!camera.film_lights.is_empty());
      self.admit_needs()?;
      if self.plugin_lead.advancing(){return self.advance_history(game,&f,&camera,alpha).map(|_|true)}
      let run=camera.film_run;
      let motion=match run{Some(run)=>Some(self.film_motion(game,run)?),None=>None};
      let advance=motion.as_ref().is_some_and(|m|m.advance);
      let since_last=if reset&&!camera.live{0.}else{
          let raw=camera.seconds-last.eye.w;
          if raw.is_finite()&&raw>0.{raw.clamp(0.,crate::gpu_sim::MAX_SIM_DT)}
          else if offline&&ticks>self.last_tick{((ticks-self.last_tick)as f32/world::HZ as f32).clamp(0.,crate::gpu_sim::MAX_SIM_DT)}
          else{0.}
      };
      // On its run a draw goes on from the tick before it, whatever was drawn last.
      let sim_dt=if run.is_some(){alpha/world::HZ as f32}else{since_last};
      let r=&mut self.steady;
      let prep=super::timestamp();
      let sight=Sight::new(&sights);
      let poses=super::timestamp();
      // On the way to a shot its actors may not be there yet.
      if advance{camera.film_actors.retain(|id,_|game.run.state.presentation(id,camera.alpha).is_some())}
      let layered=if offline&&!camera.film_actors.is_empty(){
          Some(cinema::overrides(&game.run.state,camera.alpha,&camera.film_actors)?)
      }else{None};
      let rest=motion.as_ref().map_or(camera.clear_gi&&!camera.live,|m|m.from.is_none());
      // Asked for both, as a game without emitters has no particles to enter anything.
      let entered=r.fx.enter(game.renderer_epoch,rest,origin.truncate())|(std::mem::replace(&mut self.shown_epoch,game.renderer_epoch)!=game.renderer_epoch);
      // Cloth, hair and plugins follow the game as well. Films and stills start them with the picture.
      let sim_reset=if camera.live{entered||ticks<self.last_tick||ticks>self.last_tick.saturating_add(world::HZ)}else{reset};
      // The depth on screen is from the last draw, which can be of any other moment of a film.
      // A film has to know what its particles hit. In play they wait until the models are on their way.
      let mut particles=Some((f.storm.x,camera.debug==0&&camera.effects));
      if (offline||run.is_some())&&let Some((snow,shown))=particles.take(){
          r.fx.prepare(&self.queue,layered.as_ref().unwrap_or(&game.run.state),view,camera.seconds,alpha,weather.x,weather.z,snow,shown,run.is_none());
      }
      let bend_keys=crate::bends::load_tracked(&mut f,layered.as_ref().unwrap_or(&game.run.state),&r.bends,alpha);
      crate::bends::carry_with_keys(&mut f,&last,reset,&bend_keys,&self.bend_keys);
      if let Some(v)=&mut r.world.visuals{v.set_origin(origin.truncate());v.set_film_motion(motion,r.fx.collides(),self.film.is_some());}
      if advance{
          let state=layered.as_ref().unwrap_or(&game.run.state);
          return self.advance_film(game,state,f,&camera,sight,sim_dt,center,weather).map(|_|true);
      }
      let tiles_only=camera.tiles_only;
      let skip_maps=tiles_only||offline&&matches!(f.settings[2],4|12);
      #[cfg(target_arch="wasm32")]
      let (live_active,live_freeze,live_wants_shadows)=(
          camera.live_view.as_ref().is_some_and(|v|v.active),
          camera.live_view.as_ref().is_some_and(|v|v.active&&v.freeze_shadows),
          camera.live_view.as_ref().is_some_and(|v|v.active&&(v.freeze_shadows||v.shadow_highlight.is_some()||v.overlays.iter().any(|o|o=="shadowCasters"))),
      );
      #[cfg(not(target_arch="wasm32"))]
      let (live_active,live_freeze,live_wants_shadows)=(false,false,false);
      let want_freeze=camera.freeze_shadow_attribution||live_freeze;
      let glossy_budget=camera.gpu_budget_mib.or(self.render_budgets.total_set.then_some(self.render_budgets.gpu_budget_mib));
      let glossy_fits=f.occlusion_range.w>0.&&self.program.glossy.is_some()&&glossy_budget.is_none_or(|mib|{
          let missing=std::iter::once(&self.targets).chain(self.subs.iter().map(|s|&s.targets)).filter(|t|t.glossy.is_none())
              .map(|t|crate::glossy::Targets::bytes([t.color.width,t.color.height])).sum::<usize>();
          self.non_cache_bytes(None)+missing<=mib as usize*1048576
      });
      let want_attr=camera.shadow_attribution||live_wants_shadows||want_freeze;
      let need_build_attr=want_attr&&(!want_freeze||(self.frozen_shadow_attribution.is_none()&&self.shadow_attribution.is_none()));
      let r=&mut self.steady;
      r.local.plan.detail=r.world.visuals.as_mut().map(|v|v.turn_cut(look)).unwrap_or_default();
      let alone=lenses.len()<2&&due_rtt.is_empty()&&!skip_maps;
      let from=alone.then(||crate::cascades::Eye::new(proj,height,eye.distance(center)));
      let frustum_plan=r.distant.frustums(quality.cascades,from,shadows,near_size,center,crate::cascades::detail_center(eye,focus),sun_position,self.frames,stale,offline,skip_maps);
      // From one, so that what never moved is older than any depth.
      let look=self.frames.wrapping_add(1).max(1);
      frustum_plan.bind(&mut f,shadows);
      let mut frustums=frustum_plan.frustums;
      if quality.distant_caster_lod{
          for (layer,frustum) in frustums[2..2+crate::cascades::DISTANT].iter_mut().enumerate(){
              if frustum.active{
                  frustum.caster_texels_per_m=r.distant.image.width as f32/crate::cascades::Plan::width(layer);
              }
          }
      }
      // A path traced picture follows the rays through the smoke itself.
      r.haze.view=(!skip_maps).then(||crate::haze_shadow::View::new(center,sun_position,eye.distance(focus),r.haze.side));
      let haze_view=r.haze.view.map(|v|v.frustum);
      if let Some(v)=&mut r.world.visuals{
          v.set_haze(haze_view);
          // Apply the live geometry setting to whole models as well as clusters.
          // Offline captures and full profiles retain the authored thresholds.
          v.set_model_bias(if !offline && camera.live && view.compact { self.cluster_error_scale.clamp(1., 3.) } else { 1. });
      }
      let lamp_view=local_shadow::View::of(&f);
      let gather_lamps=lamp_view.needs_casters(&camera,offline,live_active||want_attr);
      r.world.set_sun_cascades(frustums,center,quality.cascades.pair(),gather_lamps&&r.local.plan.faces>0,look);
      r.world.set_shadow_attribution(need_build_attr);
      if let Some(v)=&mut r.world.visuals{v.hold(&game.project,&r.world.manifest,&camera.held);v.allow_strands(quality.has(quality::STRANDS));v.set_wind(weather.x,camera.seconds);v.set_presentation_sim(sim_dt,offline||run.is_some(),sim_reset&&run.is_none());v.set_viewmodel_views(&vm_sights);v.set_bends(&f);v.set_presentation_preview(preview.clone());v.set_sun(&self.queue,&f,self.program.signals.baked);}
      if self.steady.follow_baked_reflections(){
          self.bind=SteadyBindings::new(&self.device,&self.program,&self.steady,self.water_records_buffer());
          self.targets.rebind_steady(&self.device,&self.program,&self.steady,self.bind.viewmodel_uniform());
          self.rebind_subs();
          self.invalidate_live_inspector();
      }
      let beyond=self.far_models(game,&sights,alpha,!camera.live);
      let r=&mut self.steady;
      if let (Some(v),Some(region),Some(live))=(&mut r.world.visuals,game.run.stream_region(),game.run.active_level().and_then(|a|a.stream.as_ref())){
          v.sync_cells(&game.project,&r.world.manifest,&region,live,&beyond,self.cells.awaited_pages(),game.run.state.tick,!camera.live).map_err(err)?;
      }
      if let Some(v)=&mut r.world.visuals{
          v.watch_breaks(|id|game.run.state.broken(id));
          if v.follow_cells(&self.queue,&r.world.manifest.visuals,!camera.live){
              let vm_u=self.bind.viewmodel_uniform();
              self.targets.rebind_models(&self.device,&self.program,&self.steady,vm_u);
              for sub in &mut self.subs{sub.rebind_models(&self.device,&self.program,&self.steady,vm_u);}
          }
      }
      let r=&mut self.steady;
      let shift=r.lamps.sync(&game.run).map_err(err)?;
      if shift!=Vec3::ZERO{r.local.plan.shift(shift);}
      let posed_state=layered.as_ref().unwrap_or(&game.run.state);
      // Before the models, which need to know what the lamps reach.
      r.lamps.sample_with_preview(&r.world.manifest,posed_state,camera.alpha.clamp(0.,1.),&sight.views().iter().map(|v|v.eye).collect::<Vec<_>>(),!camera.live,camera.lights.as_deref(),(!preview.is_empty()).then_some(&preview));
      let (own,others)=r.lamps.named();
      r.local.plan.follow(own,others);
      let lights=if offline{r.lamps.direct(&camera.film_lights)}else{r.lamps.direct_live(&camera.film_lights,&cam_view)}.map_err(err)?;
      if gather_lamps&&let Some(v)=&mut r.world.visuals{v.set_lamps(r.local.plan.reaches(lights));}
      r.custom_materials.begin_frame(&game.project,posed_state,alpha,&r.materials);
      let ground=game.run.nav.stage.as_ref().map_or_else(||game.project.game.terrain(),|s|&s.terrain);
      // The interface needs nothing of the picture, so it runs beside the models.
      let interface=self.overlay.as_mut().filter(|l|!offline&&!l.apart&&(tex.is_some()||late)&&self.ports.is_empty());
      let (queue,world,custom,boxes)=(&self.queue,&mut r.world,&mut r.custom_materials,camera.boxes.len());
      if let Some(g)=&mut world.gas{g.prepare(queue,posed_state,view,origin.truncate(),camera.seconds,alpha,camera.debug==0&&camera.effects);}
      let (fx,materials,mut tiles)=(&mut r.fx,&mut r.materials,None);
      world::parallel::beside(move||{
          world.update(queue,sight,posed_state,ground,alpha,reset,camera.audit,boxes,Some(custom))},||{
          if let Some(layer)=interface{layer.hidden=false;layer.ready(game,interface_clip.to_cols_array(),camera.alpha);}
          if let Some((snow,shown))=particles{fx.prepare(queue,posed_state,view,camera.seconds,alpha,weather.x,weather.z,snow,shown,run.is_none());}
          if !offline{tiles=Some(materials.virtual_frame(&self.device,queue));}
          meanwhile();
      });
      self.upload_material_values();
      let r=&mut self.steady;
      // Skin near enough for its light to cross pixels leaves that light to
      // the screen filter. Farther off the surface shader keeps it all, and
      // neither the mark nor the pass costs anything.
      let flesh=r.world.visuals.as_ref().map_or(0.,|v|v.flesh());
      f.shading[1]=(self.targets.skin.is_some()&&quality.has(quality::SUBSURFACE)&&camera.debug==0&&flesh>=crate::skin::NEAR[0])as u32;
      // Glossy surfaces leave their reflections to a pass of their own.
      // They keep a ray per pixel where its targets do not fit.
      if !glossy_fits{
          self.targets.glossy=None;
          for sub in &mut self.subs{sub.targets.glossy=None;}
      }
      let glossy=glossy_fits&&camera.debug==0&&self.targets.ensure_glossy(&self.device,&self.program,r)
          &&self.subs.iter_mut().all(|sub|sub.targets.ensure_glossy(&self.device,&self.program,r));
      if !glossy{f.occlusion_range.w=0.;}
      let vis_active=quality.has(quality::VIS_BUFFER)&&!matches!(f.settings[2],4|12)&&!live_active
          &&r.world.visuals.as_ref().is_some_and(|m|m.vis_supported);
      let local=match (&r.world.visuals,&layered.as_ref().unwrap_or(&game.run.state).play){
          (Some(v),Some(play))if vis_active&&quality.has(quality::DECALS)=>v.local_decals(&r.world.manifest.visuals,&play.decals),
          _=>vec![],
      };
      r.world.prepare_cuts(&self.queue,{let t=self.targets.depth.texture.size();(t.width*t.height) as f32},camera.cluster_error.unwrap_or(if offline{0.}else{-1.}),vis_active,&local,self.cluster_error_scale);
      // Account for optional targets and any instance-buffer growth before
      // admitting static depth. All views use the same visible model list.
      if !matches!(f.settings[2],4|12){
          let drawn=r.world.visuals.as_ref().map_or(Kinds::default(),|m|m.kinds(vis_active));
          self.admit_kinds(drawn)?;
      }
      if vis_active{
          self.targets.ensure_visbuffer(&self.device,&self.program,&self.steady);
          for sub in &mut self.subs{sub.ensure_visbuffer(&self.device,&self.program,&self.steady);}
      }
      let has_vm_draws=self.steady.world.visuals.as_ref().is_some_and(|m|m.has_viewmodel_draws());
      let vm_active_0=vm_enabled_0&&has_vm_draws;
      let rtt_custom_gbuf=self.steady.world.visuals.as_ref().is_some_and(|m|m.has_custom_gbuf_draws());
      let vm_custom_gbuf=self.steady.world.visuals.as_ref().is_some_and(|m|m.has_viewmodel_custom_gbuf_draws());
      if !matches!(f.settings[2],4|12){
          let vm_u=self.bind.viewmodel_uniform();
          if rtt_custom_gbuf||(vm_active_0&&vm_custom_gbuf){
              self.targets.ensure_custom_gbuf(&self.device,&self.program,&self.steady,vm_u);
          }
          for (n,(sub,lens)) in self.subs.iter_mut().zip(lenses.iter().skip(1)).enumerate(){
              let sub_vm_active=has_vm_draws&&crate::lens::viewmodel_enabled(n+1,lens.viewmodel,camera.viewmodel,stereo);
              if rtt_custom_gbuf||(sub_vm_active&&vm_custom_gbuf){
                  sub.ensure_custom_gbuf(&self.device,&self.program,&self.steady,vm_u);
              }
          }
      }
      let r=&mut self.steady;
      let refractive=quality.has(quality::REFRACTION)&&r.world.visuals.as_ref().is_some_and(|m|m.refractive());
      if r.world.visuals.as_ref().is_some_and(|m|!m.transparent_draws_slice().is_empty()){
          self.targets.ensure_veil(&self.device,&self.program,r);
          for sub in &mut self.subs{sub.ensure_veil(&self.device,&self.program,r);}
      }
      if refractive{
          self.targets.ensure_glass(&self.device,&self.program);
          for sub in &mut self.subs{sub.ensure_glass(&self.device,&self.program);}
      }
      if has_vm_draws{
          if vm_active_0{self.targets.ensure_viewmodel(&self.device);}
          for (n,(sub,lens)) in self.subs.iter_mut().zip(lenses.iter().skip(1)).enumerate(){
              if crate::lens::viewmodel_enabled(n+1,lens.viewmodel,camera.viewmodel,stereo){
                  sub.ensure_viewmodel(&self.device);
              }
          }
      }
      if f.uses_lens(){
          self.targets.ensure_lens(&self.device,&self.program,&r.closing,&r.exposure);
          for sub in &mut self.subs{sub.ensure_lens(&self.device,&self.program,&r.closing);}
      }
      if !offline&&self.quality.anti_aliasing.temporal()&&(self.steady.fx.airborne()||self.steady.world.gas.as_ref().is_some_and(|g|g.active())){
          self.targets.ensure_particles(&self.device,&self.program,&self.steady.uniform,&self.steady.closing,&self.steady.exposure);
      }
      if !due_rtt.is_empty(){
          self.prepare_rtt_slots(&due_rtt,refractive,rtt_custom_gbuf);
      }
      let r=&mut self.steady;
      let instances=super::timestamp();
      let lights=r.lamps.current();
      // Decals follow their entities. Their grid and rows sit after the
      // light clusters and are written only when one of them changed.
      let posed=layered.as_ref().unwrap_or(&game.run.state);
      let decal_alpha=camera.alpha.clamp(0.,1.);
      let decal_tick_f=posed.tick as f32+decal_alpha-1.;
      let runtime_decals=posed.play.as_ref().map(|g|&g.decals);
      let decal_vis=r.world.visuals.as_ref();
      let decal_catalog=&r.world.manifest.visuals;
      if r.decals.update_with_attachments(quality.has(quality::DECALS),quality.has(quality::DECAL_MAPS),[center.x,center.z],runtime_decals,decal_tick_f,|id|preview.lookup(posed,id,decal_alpha),|id,bone|decal_vis.and_then(|v|v.decal_attachment(decal_catalog,id,bone)),|id|r.materials.slot(id)){
          for (at,words) in r.decals.sections(){
              self.queue.write_late(&r.transport.cluster_words,(at*4)as u64,bytemuck::cast_slice(words));
          }
      }
      // Each material's relief map follows the decal rows.
      if let Some((offset,links))=r.decals.links(&r.materials.links[..]){
          self.queue.write_late(&r.transport.cluster_words,(offset*4)as u64,bytemuck::cast_slice(&links));
      }
      f.decal=r.decals.header();f.decal_grid=r.decals.grids();
      let new_light=self.light_frame==0||camera.clear_gi||camera.gi!=last.settings[3]||crate::lighting::jumped(&f,&last);
      if let Some(models)=&mut r.world.visuals{
          r.transport.refit_traced(&self.queue,models.take_traced_updates());
      }
      let moving=r.world.visuals.as_ref().map(|models|models.proxies()).unwrap_or(&[]);
      let planes=r.world.visuals.as_ref().map(|m|m.planes()).unwrap_or_default();
      f.mesh[3]=quality.mesh_visits;f.mesh_reach=Vec4::from_array(quality.mesh);
      r.transport.cells=crate::lighting::Cells::of(&game.run,f.eye.truncate());
      r.transport.news=r.world.visuals.as_ref().map(|m|m.news()).unwrap_or_default();
      r.transport.hurry(camera.settle);
      let casters=r.world.visuals.as_ref().filter(|_|gather_lamps).map(|v|[v.shadow_keys(),v.shadow_movers()]).unwrap_or_default();
      // A model's stamp follows its own sway. The generated props have none.
      // A film keeps no face where a model sways, so that no exposure shows
      // more of them than its own draws made.
      let sways=r.world.shadow_count>0||r.world.instances.count>0||offline&&r.world.visuals.as_ref().is_some_and(|v|v.has_wind());
      let wind=sways&&f.weather.x!=0.;
      let (overrides,local)=(camera.lights.is_some()||!camera.boxes.is_empty(),&mut r.local);
      world::parallel::beside(||local.plan(&lamp_view,lights,casters,wind,overrides,skip_maps,offline),
          ||r.transport.begin(&self.queue,&mut f,anchor,camera.probe_target.map(Vec3::from_array),t,env.water_y,moving,&camera.boxes,lights,new_light,camera.rays,(0,planes),quality.has(quality::MESH_TRACING)));
      r.local.prepare(&self.device,&self.queue,&mut f,lights,&r.transport.clusters,&r.transport.cluster_words,offline);
      r.lamps.bind_tables(&self.queue,&mut f,&r.transport);
      let mut shadow_state=r.world.shadow_state(&frustums,f.weather.x,camera.seconds);
      self.cells.cast(&self.device,&self.queue,r.world.visuals.as_ref(),std::array::from_fn(|k|far_field::CastView{
          frustum:frustums[k],sun:frustum_plan.suns[k],texel:f32::from_bits(frustum_plan.widths[k])/if k<2{shadows}else{r.distant.image.width} as f32}),&mut shadow_state);
      // The local shadow atlas can also grow this frame. Admit optional
      // sun copies only after that allocation has been accounted for.
      let side=self.steady.distant.image.width;
      let shadow_budget=match camera.gpu_budget_mib{
          Some(total)=>crate::shadow_cache::Budget::new(camera.shadow_cache_mib,Some(total),self.compact,self.non_cache_bytes(None),side),
          None=>crate::shadow_cache::Budget::pooled(camera.shadow_cache_mib,self.render_budgets.shadow_pool,self.live_shadow_bytes(),
              self.compact.then(||(self.render_budgets.gpu_budget_mib,self.non_cache_bytes(None))),side),
      };
      let r=&mut self.steady;
      r.distant.prepare(&self.device,&self.queue,&mut f,shadow_budget,quality.cascades,&frustum_plan,look,&shadow_state,
          std::array::from_fn(|k|r.world.visuals.as_ref().map(|v|v.sun_casters(k)).unwrap_or_default()),&self.program.sun_tiles,stale,offline,skip_maps);
      let instances_reallocated=r.world.commit_shadows(&self.queue,r.distant.actions,[&r.local.plan.updates,&r.local.plan.compositions],shadow_state.wind,&r.distant.tiles.tiles);
      if let Some(v)=&mut r.world.visuals{v.find_behind(&self.queue,camera.cluster_depth&&camera.debug==0&&!offline&&!stereo&&lenses.len()<2&&!camera.tiles_only&&!camera.settle);}
      #[cfg(not(target_arch="wasm32"))]
      self.prepare_notes(!matches!(camera.debug,4|12));
      let custom_upgraded=self.ensure_drawn_custom_pipelines(matches!(camera.debug,4|12));
      let r=&mut self.steady;
      let hazy=!skip_maps&&r.world.visuals.as_ref().is_some_and(|v|!v.haze_draws().is_empty());
      let haze_new=r.haze.prepare(&self.device,&mut f,hazy,r.clouds.shadow_size());
      if instances_reallocated||custom_upgraded||haze_new{
          self.bind=SteadyBindings::new(&self.device,&self.program,&self.steady,self.water_records_buffer());
          self.targets.rebind_steady(&self.device,&self.program,&self.steady,self.bind.viewmodel_uniform());
          self.rebind_subs();
          self.invalidate_live_inspector();
      }
      #[cfg(not(target_arch="wasm32"))]
      if self.noting{
          self.targets.ensure_notes(&self.device,&self.program,&self.steady);
          for sub in &mut self.subs{sub.targets.ensure_notes(&self.device,&self.program,&self.steady);}
      }
      if need_build_attr{
          let built=self.steady.world.build_shadow_attribution(
              self.frames.wrapping_add(1),
              ticks,
              self.steady.distant.actions,
              &self.steady.distant.reasons,
              self.steady.distant.has_dynamic,
              shadow_state.wind,
              self.clock.as_ref(),
          );
          self.shadow_attribution=Some(built);
      }
      if want_freeze{
          if self.frozen_shadow_attribution.is_none(){
              self.frozen_shadow_attribution=self.shadow_attribution.clone();
          }
      }else{
          self.frozen_shadow_attribution=None;
          if !want_attr{
              self.shadow_attribution=None;
          }
      }
      let r=&mut self.steady;
      r.medium.setup(&mut f);
      f.rtt=[0,self.rtt_populated_mask(),0,0];
      let r=&mut self.steady;
      self.cpu=[(poses-prep)as f32,(instances-poses)as f32,(super::timestamp()-instances)as f32];
      self.queue.write(&r.uniform,0,bytemuck::bytes_of(&f));
      *self.frame=f;
      self.bend_keys=bend_keys;
      let kept=self.film_history_draw(game,camera.film_history)?;
      self.prepare_native_plugins(game,camera.seconds,if offline{sim_dt}else{since_last},ticks,alpha,reset,cut,sim_reset,offline,&kept);
      self.prepare_cells(game,alpha);
      self.admit_ground()?;
      self.grade=grade;self.optics=dof_lens;self.quality=quality;
      if !self.steady.materials.detail_whole(){
          let demand=self.material_demand();
          self.steady.materials.rank_detail(&demand);
      }
      if self.steady.materials.take_changed(){self.material_ready(false)}
      if let Some(v)=self.steady.world.visuals.as_ref(){
          self.steady.materials.note_translucent_demand(v.translucent_material_demand());
      }
      if tiles.unwrap_or_else(||self.steady.materials.virtual_frame(&self.device,&self.queue)){self.tiles_ready()}
      #[cfg_attr(target_arch="wasm32",allow(unused_mut))]
      let mut marks=if camera.debug==0{self.clock.as_mut().and_then(|c|c.marks(&self.device))}else{None};
      #[cfg(not(target_arch="wasm32"))]
      {
         if let Some(h)=&self.steady.transport.hardware{let _=h.build_marked(&self.queue,marks.as_mut());}
         if settle_ray_queries(&self.device,&mut self.program,&mut self.steady.transport){
            // Its groups belong to the pipelines from before.
            let glossy=self.frame.occlusion_range.w>0.;
            for targets in std::iter::once(&mut self.targets).chain(self.subs.iter_mut().map(|s|&mut s.targets)){
               targets.glossy=None;
               if glossy{targets.ensure_glossy(&self.device,&self.program,&self.steady);}
            }
            self.bind=SteadyBindings::new(&self.device,&self.program,&self.steady,self.water_records_buffer());
            self.targets.rebind_steady(&self.device,&self.program,&self.steady,self.bind.viewmodel_uniform());
            self.rebind_subs();
         }
      }
      if !due_rtt.is_empty(){
         self.prepare_rtt_slots(&due_rtt,refractive,rtt_custom_gbuf);
      }
      let i=(self.frames%2)as usize;
      let mut commands=self.reel.begin(&self.device);
      let mut journal=Journal::default();journal.marks=marks;
      if let Some(clock)=&mut self.clock{clock.next()}
      if let Some(clock)=self.clock.as_ref().filter(|c|c.timed()&&camera.debug==0){clock.begin(&mut commands);}
      let mut encoded=self.record_shared(&mut commands,i,tiles_only,due_rtt.is_empty()&&!camera.settle,&mut journal);
      self.reel.turn(&self.device,&mut commands);
      if !due_rtt.is_empty(){
         self.steady.transport.settle(&self.queue);
         let lists=self.reel.end(commands);
         self.presentation.submit(||self.queue.submit(lists));
         let base_frame=*self.frame;
         let posed=layered.as_ref().unwrap_or(&game.run.state);
         let populated_mask=self.render_rtt_views(game,&camera,posed,&due_rtt,&base_frame,i,alpha,weather,cut,camera.debug==0&&camera.effects,camera.cluster_depth&&!offline,&mut journal);
         self.frame.rtt=[0,populated_mask,0,0];
         let r=&mut self.steady;
         if let Some(g)=&mut r.world.gas{g.prepare(&self.queue,posed,view,origin.truncate(),camera.seconds,alpha,camera.debug==0&&camera.effects);}
         r.fx.prepare(&self.queue,posed,view,camera.seconds,alpha,weather.x,weather.z,self.frame.storm.x,camera.debug==0&&camera.effects,run.is_none());
         r.world.rewind(&self.queue);
         self.queue.write(&r.uniform,0,bytemuck::bytes_of(&*self.frame));
         if !self.native_plugins.is_empty(){
             self.prepare_native_plugins(game,camera.seconds,0.,ticks,alpha,false,false,false,offline,&kept);
         }
         commands=self.device.create_command_encoder(&w::CommandEncoderDescriptor{label:Some("valley frame display")});
      }
      // Build the viewmodel uniform after RTT updates `self.frame.rtt` so
      // first-person weapon scopes read live RTT targets with zero-frame lag.
      if vm_active_0 && let Some(vm_bind)=self.bind.visuals.as_ref().and_then(|v|v.viewmodel.as_deref()){
          let (mut vm_frame,vm_clip)=build_viewmodel_frame(&self.frame,cam_view,vm_proj_0,vm_px_0,vm_near_0,vm_far_0,jitter,eye,reset,self.viewmodel_clip.map(|m|crate::lens::settle_clip(m,moved)));
          if vm_frame.occlusion_range.w>0.&&!self.targets.hold_glossy(&self.device,&self.program,&self.steady,&vm_bind.uniform){vm_frame.occlusion_range.w=0.;}
          self.queue.write_buffer(&vm_bind.uniform,0,bytemuck::bytes_of(&vm_frame));
          self.viewmodel_clip=Some(vm_clip);
          self.viewmodel_active=true;
      }else{
          self.viewmodel_clip=None;
          self.viewmodel_active=false;
      }
      if tiles_only{
          journal.add(Pass::Forward);
          let mut pass=commands.begin_render_pass(&w::RenderPassDescriptor{label:Some("film tile requests"),
              color_attachments:&self.targets.forward_attachments(false,false,false)[..self.program.signals.formats().len()],
              depth_stencil_attachment:z_attach_scene(&self.targets.depth.view),..Default::default()});
          self.record_coverage(&mut pass,false,Share::All,false);
          drop(pass);
          // A film adds up the requests of an exposure itself, with `filmTiles`.
          if !offline&&let (Some(requests),Some(gather))=(self.targets.signals.feedback.as_ref(),self.program.gather.as_ref()){
              self.steady.materials.tiles.encode(&self.device,&self.queue,&mut commands,gather,&requests.view,[requests.width,requests.height],1,None,true,true);
          }
      }else if !camera.settle{
          encoded|=self.record(&mut commands,i,display.is_some()||late,display.as_ref(),camera.cluster_depth&&!offline,&mut journal,0);
      }
      self.steady.transport.settle(&self.queue);
      #[cfg(not(target_arch="wasm32"))]
      if late&&let Some(output)=&self.output{
          // Whatever the scene reads is written by now.
          let lists=self.reel.so_far();
          self.presentation.submit_scene(||self.queue.submit(lists));
          tex=self.presentation.ask(output,&self.device,&self.config)?;
          display=tex.as_ref().map(|tex|tex.texture().create_view(&Default::default()));
      }
      if camera.debug==0&&!tiles_only&&let Some(display)=&display{encoded|=self.finish(&mut commands,i,display,&mut journal,0);}
      if lenses.len()>1&&let Some(display)=&display{
          let shared=views::Shared{base:*self.frame,cut:display_cut,effects:camera.debug==0&&camera.effects,cluster_depth:camera.cluster_depth,history:i,weather,stereo};
          journal.part(&mut commands,"otherViews");
          commands=self.follow(game,&camera,&lenses,shared,display,commands)?;
          journal.end(&mut commands);
      }
      journal.part(&mut commands,"debugLines");
      if !offline&&let Some(destination)=&display{self.debug_draw.record(game.run.state.play.as_ref().and_then(|p|p.debug.shared()),&self.device,&self.queue,&mut commands,destination,&self.targets.depth.view,self.config.format,self.surface_white(),interface_clip.to_cols_array(),[self.config.width as f32,self.config.height as f32],[jitter.x*0.5,-jitter.y*0.5]);}
      journal.end(&mut commands);
      #[cfg(target_arch="wasm32")]
      if !offline && let (Some(lv), Some(destination)) = (camera.live_view.as_ref().filter(|v| v.active), display.as_ref()) {
         self.encode_live_view(game, &mut commands, destination, lv)?;
      }
      if let Some(layer)=&mut self.overlay{layer.camera=interface_clip.to_cols_array();layer.depth_offset=[jitter.x*0.5,-jitter.y*0.5];}
      if !offline&&self.overlay.as_ref().is_some_and(|l|!l.apart)&&let Some(destination)=&display{
         journal.add(Pass::Overlay);
         let ts=self.clock.as_ref().filter(|_|camera.debug==0).and_then(|c|if c.timed(){Some(c.render(10))}else{c.closing(1)});
         // UI and pointer projection use the stable camera after temporal resolve.
         // Only scene-depth reads need the current jitter in texture coordinates.
         let mut layer=self.overlay.take().unwrap();
         journal.part(&mut commands,"interface");
         layer.depth_offset=[jitter.x*0.5,-jitter.y*0.5];
         let outcome=if self.ports.is_empty(){
            layer.hidden=false;
            layer.record(game,&self.device,&self.queue,&mut commands,destination,&self.targets.depth.view,interface_clip.to_cols_array(),camera.alpha,ts)
         }else{
            let views:JsResult<Vec<_>>=lenses.iter().enumerate().map(|(k,l)|{
               let target=self.view_targets(k)?;
               let dims=target.dimensions();
               let optic=l.optic(dims[0]as f32,dims[1]as f32);
               Ok(crate::ui::OverlayView{vp:(optic.proj*optic.view).to_cols_array(),port:self.ports[k],depth:&target.depth.view,
                  depth_offset:if k==0{[jitter.x*0.5,-jitter.y*0.5]}else{[0.,0.]}})
            }).collect();
            match views{
               Ok(views)=>layer.record_views(game,&self.device,&self.queue,&mut commands,destination,&self.targets.depth.view,&views,stereo,xr_rig.as_ref(),camera.alpha,ts),
               Err(e)=>Err(e),
            }
         };
         self.overlay=Some(layer);
         outcome?;
         journal.end(&mut commands);
      }
      let sample=if camera.debug==0{self.clock.as_mut().filter(|c|c.timed()).and_then(|c|c.resolve(&mut commands,&self.device,self.frames+1,encoded,journal.marks.take()))}else{None};
      let lists=self.reel.end(commands);
      let submission=self.presentation.submit(||self.queue.submit(lists));
      #[cfg(not(target_arch="wasm32"))]
      if let Some(tex)=&tex{self.record_capture(tex.texture())}
      #[cfg(target_arch="wasm32")]
      if let Some(tex)=&tex{self.presented.copy(&self.device,&self.queue,tex.texture())}
      self.journal=journal;
      if let (Some(data),Some(clock))=(sample,&mut self.clock){clock.collect(data)}
      if offline||!tiles_only{self.light_frame=self.light_frame.saturating_add(1);}
      let shown=tex.is_some();
      if let Some(tex)=tex{self.presentation.finish(tex,&self.queue,submission)?;}
      self.frames=self.frames.wrapping_add(1);self.last_tick=ticks;self.generation+=1;
      #[cfg(not(target_arch="wasm32"))]self.compile_later(tiles_only)?;
      Ok(shown||!late)
   }
}
impl Renderer{
   /// What a game that runs has to know of its pictures now and then: the
   /// graphics memory, the output and what the picture lacks. To gather all
   /// that `report` holds takes longer than a picture may, so this adds one
   /// part to `report`. Ask for the parts from 0 on, one in each picture, until
   /// it says that nothing is missing.
   pub fn glance(&self,part:u32,report:&mut Value)->bool{
       let r=&self.steady;
       let visuals=r.world.visuals.as_ref();
       match part{
           0=>{
               let pools=self.pools_report(self.non_cache_bytes(None)+r.distant.static_bytes());
               *report=json!({"memoryPools":pools,"scalableTargetBytes":self.targets.scalable_bytes()+
                   self.subs.iter().map(views::Sub::scalable_bytes).sum::<usize>()});
           }
           1=>report["geometry"]=json!({"visuals":visuals.map(|v|v.lacks())}),
           2=>report["shading"]=self.shading_report(),
           _=>{
               let plan=&r.local.plan;
               report["localShadows"]=json!({"fallback":plan.fallback(),"waitingForDepth":plan.waiting_for_depth,"requests":plan.requested,"atlas":plan.edge});
               report["virtualTexture"]=self.virtual_report();
               report["output"]=self.output_mode.status(&self.config,self.clock.as_ref());
               report["device"]=json!({"timestampsAvailable":self.device_info["timestampsAvailable"]});
               report["frame"]=json!(self.frames);
               report["mode"]=json!(self.frame.settings[3]);
               report["notices"]=json!(crate::notices::notices(report));
               return true
           }
       }
       false
   }
  /// Every pool with its limit and use, and what the rest of the renderer
  /// holds. `bytes` is the estimate of everything together.
  fn pools_report(&self,bytes:usize)->Value{
      let r=&self.steady;let b=&self.render_budgets;let p=&self.pools;
      let copies=r.distant.static_bytes();
      let live=self.live_shadow_bytes();
      let geometry=r.world.visuals.as_ref().map(|v|v.residency_report()).unwrap_or_default();
      let models=geometry["poolBytes"].as_u64().unwrap_or(0) as usize;
      let textures=r.materials.pool_report(b);
      let held=textures["used"].as_u64().unwrap_or(0) as usize;
      let shadows=live+copies;
      let other=bytes.saturating_sub(held+models+shadows);
      let copying=r.distant.refresh_report()["staticCache"].take();
      // A phone drops its shadow copies before anything runs short, unless
      // the player reserved room for them.
      let kept=held+models+shadows-if b.tier.compact()&&copying["mode"]=="auto"{copies}else{0};
      json!({
          "textures":textures,
          "geometry":{"limit":b.geometry_budget,"used":geometry["residentBytes"].as_u64().unwrap_or(0),"allocated":models,
              "evictions":geometry["evictions"].as_u64().unwrap_or(0),"pagesRefused":geometry["deferred"].as_u64().unwrap_or(0),
              "resizes":geometry["resizes"].as_u64().unwrap_or(0),"resizedFrame":p.resized,"resizing":geometry["resizing"].as_bool().unwrap_or(false),
              "errorScale":r.world.visuals.as_ref().and_then(|v|v.cuts.as_ref()).map_or(1.,|c|c.scale())},
          "shadows":{"limit":b.shadow_pool,"used":shadows,"live":live,"copies":copies,
              "evictions":copying["evictions"].as_u64().unwrap_or(0)},
          "other":{"limit":crate::pools::rest(b,p.card.as_ref(),kept),"used":other},
          "total":bytes,
          "asked":{"textures":p.asked.texture_pool,"geometry":p.asked.geometry_budget,"shadows":p.asked.shadow_pool},
          "card":p.card.map(|c|c.report()),
          "systemCuts":p.watch.cuts,"systemRaises":p.watch.raises,
      })
  }
  /// About once a second, see whether another program left this one less
  /// graphics memory, and fit the pools to it.
  #[cfg(not(target_arch="wasm32"))]
  fn follow_memory(&mut self){
      let now=crate::timestamp();
      if now<self.pools.polled+1000.{return}
      self.pools.polled=now;
      let card=self.pools.probe.read();
      self.pools.card=Some(card);
      if let Some(next)=self.pools.watch.poll(&self.pools.asked,&self.render_budgets,&card){self.resize_pools(next)}
  }
  #[cfg(not(target_arch="wasm32"))]
  fn resize_pools(&mut self,next:crate::tier::RenderBudgets){
      self.render_budgets=next;
      if let Some(v)=self.steady.world.visuals.as_mut(){v.retarget_pool(next.geometry_budget)}
      let r=&mut self.steady;
      let [tiles,arrays]=r.materials.resize(&self.device,&self.queue,&r.world.manifest.materials,&next);
      if arrays{self.material_ready(true)}else if tiles{self.tiles_ready()}
  }
  /// The quality tier in use, after the project or graphics card had its say.
  #[cfg(not(target_arch="wasm32"))]
  pub fn tier_name(&self)->&'static str{self.tier.name()}
  /// Pretend the card has this much memory, or stop pretending. The tier
  /// stays; only the pools follow. For tests.
  #[cfg(not(target_arch="wasm32"))]
  pub fn pretend_memory(&mut self,mib:Option<u32>){self.pools.probe.pretend(mib);self.pools.polled=f64::NEG_INFINITY;}
  /// Shadow depth a frame cannot do without, and the local lights' copies.
  fn live_shadow_bytes(&self)->usize{
      self.steady.shadow.iter().map(|i|i.bytes).sum::<usize>()+self.steady.distant.live_bytes()+self.steady.local.depth_bytes()
  }
  /// Estimate from the same allocation inventory for cache admission and
  /// reporting. Exclude optional backups to avoid feeding them back into
  /// their own headroom. The draw path never serializes a report.
  fn non_cache_bytes(&self, mut list: Option<&mut Vec<Value>>) -> usize {
      let r=&self.steady;
      let cloud_bytes=r.clouds.bytes()+self.targets.clouds.bytes()+r.dome.cloud_sky_bytes();
      let haze_bytes=r.haze.bytes();
      let mut bytes=(if self.clock.is_some(){32768}else{0})+r.medium.bytes+cloud_bytes+haze_bytes+r.local.bytes()
          +r.distant.live_bytes()+r.dome.bytes+r.materials.bytes+r.world.gpu_bytes()+r.transport.bytes
          +if r.custom_materials.enabled{r.custom_materials.buffer.size()as usize}else{0}
          +r.fx.bytes()+self.cells.picture_bytes()+self.water_records_fallback.size()as usize+349524+std::mem::size_of::<Frame>();
      if let Some(a)=list.as_deref_mut(){
          a.push(json!({"id":"localShadows","bytes":r.local.bytes()}));
          a.push(json!({"id":"volumeGrid","bytes":r.medium.bytes}));
          a.push(json!({"id":"volumetricClouds","bytes":cloud_bytes}));
          a.push(json!({"id":"softShadow","bytes":haze_bytes}));
          a.push(json!({"id":"particles","bytes":r.fx.bytes()}));
          a.push(json!({"id":"distantSun","bytes":r.distant.live_bytes()}));
      }
      if let Some(overlay)=&self.overlay{
          let interface_bytes=overlay.memory();
          bytes+=interface_bytes;
          if let Some(a)=list.as_deref_mut(){a.push(json!({"id":"interface","bytes":interface_bytes}));}
      }
      if let Some(survey)=&self.survey{
          bytes+=survey.bytes();
          if let Some(a)=list.as_deref_mut(){a.push(json!({"id":"visibilitySurvey","bytes":survey.bytes()}));}
      }
      if let Some(vis)=&self.targets.vis{
          bytes+=vis.bytes;
          if let Some(a)=list.as_deref_mut(){a.push(json!({"id":"visBuffer","bytes":vis.bytes}));}
      }
      if let Some(cg)=&self.targets.custom_gbuf{
          bytes+=cg.memory();
          if let Some(a)=list.as_deref_mut(){a.push(json!({"id":"customGbuf","bytes":cg.memory()}));}
      }
      if let Some(capture)=self.film.as_ref(){bytes+=capture.bytes();}
      bytes+=self.lead.bytes()+self.plugin_lead.bytes();
      for img in self.targets.allocations().into_iter().chain(self.targets.glossy.iter().flat_map(|g|g.images())).chain(self.targets.viewmodel_depth.iter()).chain(self.targets.particles.iter().flat_map(|v|v.images())).chain(self.targets.signals.iter()).chain(r.shadow.iter()).chain(&self.targets.custom.images){
          bytes+=img.bytes;
          if let Some(a)=list.as_deref_mut(){
              a.push(json!({"id":img.name,"bytes":img.bytes,"width":img.width,"height":img.height,"format":format!("{:?}",img.texture.format())}))
          }
      }
      if let Some(vm)=self.bind.visuals.as_ref().and_then(|v|v.viewmodel.as_deref()){
          bytes+=vm.uniform.size() as usize;
      }
      for (k,size) in self.subs.iter().map(views::Sub::bytes).enumerate(){
          bytes+=size;
          if let Some(a)=list.as_deref_mut(){a.push(json!({"id":format!("view{}",k+1),"bytes":size}));}
      }
      if r.rtt.bytes()>0{
          bytes+=r.rtt.bytes();
          if let Some(a)=list.as_deref_mut(){a.push(json!({"id":"rttTargets","bytes":r.rtt.bytes()}));}
      }
      for (k,slot) in self.rtt_slots.iter().enumerate(){
          if let Some(s)=slot{
              let size=s.bytes();
              bytes+=size;
              if let Some(a)=list.as_deref_mut(){a.push(json!({"id":format!("rttSlot{k}"),"bytes":size}));}
          }
      }
      bytes
  }
  /// Resolved lighting settings of the last draw. A pass timing names the
  /// submission it was measured on, which trails the current frame.
  fn shading_report(&self)->Value{
      let mut report=self.quality.report();
      let pass=|i:usize|self.clock.as_ref().and_then(|c|c.lighting(i));
      report["ambientOcclusion"]["timing"]=match (pass(0),pass(1)){
          (Some((frame,trace)),Some((_,filter)))=>json!({"frame":frame,"traceMs":trace,"filterMs":filter,"source":"timestamp-query","includes":"sun contact shadow"}),
          _=>json!({"unavailable":"No completed timestamp batch for an interactive frame."}),
      };
      let mut clusters=self.steady.transport.clusters.report();
      clusters["enabled"]=json!(self.quality.has(quality::LIGHT_CLUSTERS));
      clusters["proxyLampVisits"]=json!(self.quality.proxy_lamp_visits);
      let mut fallback_lamps=[false;crate::lighting::clusters::MAX_LAMPS];
      for e in &self.steady.local.plan.entries{
          if !e.valid&&e.key.lamp<fallback_lamps.len(){fallback_lamps[e.key.lamp]=true;}
      }
      let traced_active=self.quality.has(quality::MESH_TRACING)&&self.steady.transport.traced.tree>0;
      let telemetry=self.steady.transport.clusters.shadow_telemetry(
          &self.steady.local.plan.modes,
          &self.steady.transport.bright,
          self.quality.has(quality::LOCAL_MAPS),
          &fallback_lamps,
          self.steady.transport.nodes.len(),
          self.steady.transport.traced.rows,
          traced_active,
      );
      if let (Some(dst),Some(src))=(clusters.as_object_mut(),telemetry.as_object()){
          for (k,v) in src{dst.insert(k.clone(),v.clone());}
      }
      // Lamps are evaluated inside these passes, so compare them between
      // a draw with clusters and one that requests the fixed grid.
      let recent=|i:usize|self.clock.as_ref().and_then(|c|c.recent_pass(i));
      clusters["timing"]=match (recent(4),recent(3),recent(6)){
          (Some((frame,forward)),indirect,compose)=>json!({"frame":frame,"forwardMs":forward,"indirectMs":indirect.map(|v|v.1),"composeMs":compose.map(|v|v.1),"source":"timestamp-query","includes":"all shading in each pass"}),
          _=>json!({"unavailable":"No undrained timestamp batch for an interactive frame."}),
      };
      report["lightClusters"]=clusters;
      // Decals add no pass. Their cost is inside the forward pass.
      let mut decals=self.steady.decals.report(self.quality.has(quality::DECALS));
      decals["timing"]=match recent(4){
          Some((frame,forward))=>json!({"frame":frame,"forwardMs":forward,"source":"timestamp-query","includes":"all shading in the forward pass"}),
          None=>json!({"unavailable":"No undrained timestamp batch for an interactive frame."}),
      };
      report["decals"]=decals;
      report["foliageBends"]=json!({"active":self.frame.bend[0],"limit":world::MAX_BENDS});
      report["refraction"]["sceneBytes"]=json!(self.targets.scene.bytes);
      report["refraction"]["drawn"]=json!(self.journal.has_refraction());
      report["refraction"]["timing"]=match pass(4){
          Some((frame,ms))=>json!({"frame":frame,"transparentMs":ms,"source":"timestamp-query","includes":"every transparent surface of the frame; the scene copy before it is not timed"}),
          None=>json!({"unavailable":"No completed timestamp batch drew glass."}),
      };
      // The filter runs only on frames with skin near the camera.
      let skin=&mut report["subsurface"];
      skin["available"]=json!(self.targets.skin.is_some());
      skin["drawn"]=json!(self.journal.has_subsurface());
      skin["reachPx"]=json!(self.steady.world.visuals.as_ref().map_or(0.,|v|v.flesh()));
      skin["lightBytes"]=json!(self.targets.signals.scatter.as_ref().map_or(0,|i|i.bytes));
      skin["timing"]=match pass(5){
          Some((frame,ms))=>json!({"frame":frame,"filterMs":ms,"source":"timestamp-query","includes":"the screen filter alone; skin shading is inside the forward pass"}),
          None=>json!({"unavailable":"No completed timestamp batch drew the skin filter."}),
      };
      // Strands draw only for hair that holds them, once it is wide enough.
      let (widest,parts,triangles)=self.steady.world.visuals.as_ref().map_or((0.,0,0),|v|v.strands());
      let hair=&mut report["strands"];
      hair["drawn"]=json!(parts>0);
      hair["parts"]=json!(parts);
      hair["triangles"]=json!(triangles);
      hair["widestPx"]=json!(widest);
      // Probe rays trace in the indirect pass and reflections in the forward pass.
      let traced=&self.steady.transport.traced;
      let mesh=&mut report["meshTracing"];
      mesh["glossyPass"]["drawn"]=json!(self.frame.occlusion_range.w>0.);
      mesh["glossyPass"]["targetBytes"]=json!(self.targets.glossy_bytes());
      mesh["glossyPass"]["rayQueries"]=json!(self.program.glossy.as_ref().is_some_and(|g|g.ray_queries));
      if let Some((frame,ms))=pass(12){mesh["glossyPass"]["timing"]=json!({"frame":frame,"computeMs":ms,"source":"timestamp-query"});}
      mesh["enabled"]=json!(self.quality.has(quality::MESH_TRACING)&&traced.tree>0);
      mesh["scene"]=crate::traced::summary_with_refits(&traced.summary,traced.rows,traced.capacity,self.compact,traced.reason.as_deref(),traced.tlas_refits);
      #[cfg(not(target_arch="wasm32"))]
      {mesh["rayQueries"]=self.steady.transport.hardware.as_ref().map_or(Value::Null,|h|h.summary());}
      mesh["timing"]=match (recent(3),recent(4)){
          (Some((frame,indirect)),forward)=>json!({"frame":frame,"indirectMs":indirect,"forwardMs":forward.map(|v|v.1),"source":"timestamp-query",
              "includes":"indirectMs: every probe and local reflection update; forwardMs: all shading in the forward pass, traced reflections included"}),
          _=>json!({"unavailable":"No undrained timestamp batch for an interactive frame."}),
      };
      report["screenSpaceGi"]=json!({
          "enabled":!self.compact&&self.targets.signals.indirect.is_some()&&self.frame.settings[2]==0&&self.frame.settings[3]!=3,
          "separatedSpecularSsr":self.targets.signals.indirect.is_some(),
          "halfResolution":[self.targets.ssgi.width,self.targets.ssgi.height],
          "bytes":self.targets.signals.indirect.as_ref().map_or(0,|i|i.bytes)+self.targets.ssgi_trace.bytes+self.targets.ssgi.bytes,
      });
      report["sunShadows"]=self.steady.distant.report(self.frame.grade.z*self.steady.shadow[0].width as f32,self.steady.shadow[0].width,self.clock.as_ref());
      report["sunShadows"]["casterCut"]=json!(self.clock.as_ref().and_then(|c|c.lighting(CASTER_PAIR))
          .map(|(frame,ms)|json!({"frame":frame,"ms":ms,"source":"timestamp-query","includes":"the choice of clusters that the cascades draw"})));
      let (sw_clusters,sw_indices,hw_clusters,foliage_dense)=self.steady.world.visuals.as_ref()
          .and_then(|m|m.cuts.as_ref())
          .map_or((0,0,0,0),|c|c.sw_stats());
      let vis_rep=&mut report["visBuffer"];
      vis_rep["supported"]=json!(self.steady.world.visuals.as_ref().is_some_and(|m|m.vis_supported));
      if let Some(why)=self.steady.world.visuals.as_ref().map_or(Some("the scene has no models"),|m|m.vis_missing.as_deref()){vis_rep["reason"]=json!(why)}
      vis_rep["drawn"]=json!(self.journal.has_visbuffer());
      vis_rep["swClusters"]=json!(sw_clusters);
      vis_rep["swTriangles"]=json!(sw_indices/3);
      vis_rep["hwClusters"]=json!(hw_clusters);
      vis_rep["foliageDenseClusters"]=json!(foliage_dense);
      vis_rep["bufferBytes"]=json!(self.targets.vis.as_ref().map_or(0,|v|v.bytes));
      if let Some(vis)=&self.targets.vis{
          vis_rep["targets"]=vis.report();
      }
      vis_rep["timing"]=match pass(crate::visbuffer::VIS_TIMING_PAIR){
          Some((frame,ms))=>json!({"frame":frame,"unpackMs":ms,"source":"timestamp-query","includes":"visibility buffer screen-space unpack pass"}),
          None=>json!({"unavailable":"No completed timestamp batch ran the visibility buffer."}),
      };
      let [iw,ih,rw,rh]=self.targets.dimensions();
      let scale=if self.frame.lens.w.is_finite(){self.frame.lens.w.clamp(0.,MAX_RENDER_SCALE)}else{1.};
      let rcas_gain=quality::tsr_rcas_gain(scale,!self.quality.offline&&self.quality.has(quality::TSR_RCAS),self.frame.settings[2],self.frame.display[0].w);
      let up=&mut report["upscaling"];
      up["internal"]=json!([iw,ih]);
      up["resolve"]=json!([rw,rh]);
      up["scale"]=json!((scale as f64*1000.).round()/1000.);
      up["active"]=json!(!self.quality.offline&&self.frame.settings[2]==0&&scale<0.99);
      up["rcasGain"]=json!((rcas_gain as f64*1000.).round()/1000.);
      let jittered=self.quality.anti_aliasing.temporal()&&(self.frame.lens.y!=0.||self.frame.lens.z!=0.);
      up["jitterPhases"]=json!(if jittered{quality::tsr_jitter_phases(scale)}else{1});
      report["postProcess"]=json!({
          "bloom":self.quality.bloom,
          "motionBlur":!self.quality.offline&&self.tier.lens_effects()&&self.quality.motion_blur,
          "depthOfField":!self.quality.offline&&self.tier.lens_effects()&&self.quality.depth_of_field,
      });
      report["geometry"]=json!({"clusterErrorScale":self.cluster_error_scale});
      report
  }
  /// How streamed ground takes the light of lamps, once that is compiled.
  fn ground_lamps(&self)->Option<&far_field::Pipelines>{
      self.program.lit_ground.as_ref().filter(|p|p.fit(self.program.signals.formats()))
  }
  fn sun_maps<'a>(&'a self,r:&'a Persistent,p:&'a Programs)->far_field::SunMaps<'a>{
      far_field::SunMaps{device:&self.device,pair:&r.shadow.view,distant:&r.distant.image.view,filter:&p.shadow_filter,
          sky:r.dome.reflection_view(r.clouds.sky_coupled()),wrap:&p.tile,probes:&r.transport.buffers[0]}
  }
  /// Decide whether this frame takes notes, and ready what they refer to.
  #[cfg(not(target_arch="wasm32"))]
  fn prepare_notes(&mut self,wanted:bool){
      self.noting=false;
      #[cfg(test)]
      let wanted=wanted&&!crate::notes::OFF.get();
      let Some(v)=self.steady.world.visuals.as_mut()else{return};
      if wanted&&self.program.custom.takes_notes()&&v.custom_gbuf_ranges().iter().any(crate::visual::Visuals::may_note){
          self.noting=v.tell_starts(&self.queue);
      }
      if let Some(c)=v.cuts.as_mut(){c.keep_first(&self.device,&self.queue,self.noting);}
  }
  /// What draws a range with notes in this frame, or None if it draws the ordinary way.
  fn noted(&self,range:&crate::visual::CustomRange)->Option<(&[RenderPipeline;2],&[RenderPipeline;2],&[BindGroup;4])>{
      #[cfg(not(target_arch="wasm32"))]
      if self.noting&&crate::visual::Visuals::may_note(range){
          let programs=self.program.custom.get(range.master)?.programs.noted()?;
          let groups=self.bind.visuals.as_ref()?.custom.get(&range.master)?.noted.as_ref()?;
          return Some((&programs.note,&programs.fill,groups));
      }
      #[cfg(target_arch="wasm32")]
      let _=range;
      None
  }
  fn ensure_drawn_custom_pipelines(&mut self,ids:bool)->bool{
      if self.program.custom.is_empty(){return false}
      let mut needs:std::collections::BTreeMap<u32,custom_pipelines::MasterNeed>=Default::default();
      let tid=self.steady.custom_materials.terrain_master_id;
      if tid!=0&&self.program.custom.get(tid).is_some_and(|m|m.programs.has_surface){
          needs.entry(tid).or_default().forward.terrain_scenery=true;
      }
      if let Some(vis)=&self.steady.world.visuals{
          #[cfg(not(target_arch="wasm32"))]
          let noting=self.noting;
          #[cfg(target_arch="wasm32")]
          let noting=false;
          let note_opaque=|range:&crate::visual::CustomRange,held:bool,needs:&mut std::collections::BTreeMap<u32,custom_pipelines::MasterNeed>|{
              let Some(active)=self.program.custom.get(range.master)else{return};
              let mp=&active.programs;
              let entry=needs.entry(range.master).or_default();
              if range.deferred{
                  let once=noting&&!held&&!range.masked;
                  entry.gbuf.noted|=once;
                  entry.gbuf.gbuf_model|=!once||self.program.rtt||mp.cannot_note();
              }else{
                  match range.program{
                      crate::visual::Program::Plain|crate::visual::Program::Coat=>entry.forward.solid=true,
                      crate::visual::Program::Deep=>entry.forward.deep=true,
                      crate::visual::Program::Living=>entry.forward.living=true,
                      crate::visual::Program::Hair=>entry.forward.hair=true,
                  }
              }
              if range.masked{
                  if mp.has_vertex||mp.has_mask||mp.has_surface{entry.gbuf.coverage_0=true;}
              }else if mp.has_vertex{
                  entry.gbuf.solid_coverage=true;
              }
              if ids&&(mp.has_vertex||mp.has_mask||(range.masked&&mp.has_surface)){
                  entry.gbuf.coverage_1=true;
              }
          };
          for range in vis.custom_opaque_ranges(){note_opaque(range,false,&mut needs);}
          for range in vis.custom_viewmodel_opaque_ranges(){note_opaque(range,true,&mut needs);}
          for draw in vis.transparent_draws_slice(){
              if draw.custom_master!=0&&let Some(active)=self.program.custom.get(draw.custom_master){
                  let mp=&active.programs;
                  let entry=needs.entry(draw.custom_master).or_default();
                  if draw.unlit{entry.forward.blend_unlit=true;}else{entry.forward.blend=true;}
                  if ids&&(mp.has_vertex||mp.has_mask){entry.gbuf.coverage_1=true;}
              }
          }
          for draw in vis.surface_layer_draws(){needs.entry(draw.custom_master).or_default().gbuf.layer=true;}
          for draw in vis.haze_draws(){needs.entry(draw.custom_master).or_default().gbuf.haze=true;}
          for draw in vis.viewmodel_transparent_draws_slice(){
              if draw.custom_master!=0&&let Some(active)=self.program.custom.get(draw.custom_master){
                  let mp=&active.programs;
                  let entry=needs.entry(draw.custom_master).or_default();
                  entry.forward.viewmodel_blend=true;
                  if ids&&(mp.has_vertex||mp.has_mask){entry.gbuf.coverage_1=true;}
              }
          }
          let note_shadow=|master:u32,masked:bool,needs:&mut std::collections::BTreeMap<u32,custom_pipelines::MasterNeed>|{
              let entry=needs.entry(master).or_default();
              if masked{entry.gbuf.shadow_cutout=true;}else{entry.gbuf.shadow_opaque=true;}
          };
          for range in vis.custom_shadow_ranges(){note_shadow(range.master,range.masked,&mut needs);}
          for run in vis.lamp_cuts().filter(|run|run[0].master!=0){note_shadow(run[0].master,run[0].masked,&mut needs);}
          for k in 0..crate::cascades::CASCADES{
              for dynamic in [false,true]{
                  for range in vis.custom_cascade_ranges(k,dynamic){note_shadow(range.master,range.masked,&mut needs);}
                  for run in vis.cascade_cuts(k,dynamic).filter(|run|run[0].master!=0){note_shadow(run[0].master,run[0].masked,&mut needs);}
              }
          }
      }
      let upgraded=self.program.custom.ensure_needs(&self.device,self.program.graph.spec.as_ref(),&needs);
      let terrain_mismatch=self.bind.custom_terrain.as_ref().map_or(0,|(id,_)|*id)!=tid
          &&tid!=0
          &&self.program.custom.get(tid).is_some_and(|m|m.programs.terrain_scenery().is_some());
      upgraded||terrain_mismatch
  }
  pub(super) fn record_scenery(&self,pass:&mut w::RenderPass<'_>,i:usize){
      let p=&self.program;let geo=&self.steady.world;let b=&self.bind;
      pass.set_vertex_buffer(0,geo.fixed.slice(..));
      pass.set_vertex_buffer(1,geo.instances.buffer.slice(..));
      pass.set_index_buffer(geo.sorted.slice(..),w::IndexFormat::Uint32);
      if let Some((tid,terrain_bg))=&b.custom_terrain
          &&let Some(pipe)=p.custom.get(*tid).and_then(|m|m.programs.terrain_scenery())
      {
          pass.set_pipeline(pipe);pass.set_bind_group(0,&terrain_bg[i],&[]);
          pass.draw_indexed_indirect(&geo.commands,0);
          if geo.instances.count>0{
              pass.set_pipeline(&p.scenery);pass.set_bind_group(0,&b.scenery[i],&[]);
              geo.instances.draw(pass,&geo.source,false);
          }
      }else{
          pass.set_pipeline(&p.scenery);pass.set_bind_group(0,&b.scenery[i],&[]);
          pass.draw_indexed_indirect(&geo.commands,0);
          geo.instances.draw(pass,&geo.source,false);
      }
  }
  pub(super) fn record_custom_gbuf(&self,e:&mut w::CommandEncoder,cg:&crate::custom_gbuf::CustomGbufTargets,depth_view:&w::TextureView,share:Share,noting:bool){
      let p=&self.program;let geo=&self.steady.world;let b=&self.bind;
      let Some((m_vis,bind))=geo.visuals.as_ref().zip(b.visuals.as_ref())else{return};
      let ranges=m_vis.custom_gbuf_ranges();
      if ranges.is_empty(){return}
      let filled=noting&&self.record_noted_surfaces(e,cg);
      let ordinary=|range:&&crate::visual::CustomRange|!noting||self.noted(range).is_none();
      if filled&&!ranges.iter().any(|r|ordinary(&r)){return}
      let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{
          label:Some("custom material gbuffer"),
          timestamp_writes:None,
          color_attachments:&cg.color_attachments(filled),
          depth_stencil_attachment:Some(w::RenderPassDepthStencilAttachment{
              view:depth_view,
              depth_ops:None,
              stencil_ops:None,
          }),
          ..Default::default()
      });
      for range in ranges.iter().filter(ordinary){
          let Some((active,cbind))=p.custom.get(range.master).zip(bind.custom.get(&range.master))else{continue};
          let (Some(pipe),Some(bg))=(active.programs.gbuf_model(),cbind.gbuf_model.as_ref())else{continue};
          pass.set_pipeline(pipe);pass.set_bind_group(0,bg,&[]);
          m_vis.draw_custom(&mut pass,range,share);
      }
  }
  /// Draw what draws once into the depth, with a note per pixel. It comes after
  /// everything else in the depth, so that no note is left where that is in front.
  /// `share` says which whole pieces. `late` is for what the first depth of the frame
  /// shows to be in sight after all, `clumps` whether some of that is of cuts.
  fn record_notes(&self,e:&mut w::CommandEncoder,share:Option<Share>,late:bool,clumps:bool){
      #[cfg(not(target_arch="wasm32"))]
      {
          let v=&*self.targets;
          let (Some(notes),Some(models))=(&v.notes,self.steady.world.visuals.as_ref())else{return};
          let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{
              label:Some(if late{"late geometry with notes"}else{"geometry with notes"}),timestamp_writes:None,
              color_attachments:&[attach(&notes.notes,late)],depth_stencil_attachment:z_load(&v.depth.view),..Default::default()});
          for range in models.custom_gbuf_ranges(){
              let Some((note,_,groups))=self.noted(range)else{continue};
              pass.set_pipeline(&note[usize::from(late)]);pass.set_bind_group(0,&groups[if late{3}else{0}],&[]);
              if let Some(share)=share{models.draw_custom_direct(&mut pass,range,share);}
              if !late{models.draw_custom_cuts(&mut pass,range);}
              else if clumps{models.draw_custom_cuts_late(&mut pass,range);}
          }
      }
      #[cfg(target_arch="wasm32")]
      let _=(e,share,late,clumps);
  }
  /// Work out the surface of every pixel that has a note. Returns whether it cleared the targets.
  fn record_noted_surfaces(&self,e:&mut w::CommandEncoder,cg:&crate::custom_gbuf::CustomGbufTargets)->bool{
      #[cfg(not(target_arch="wasm32"))]
      {
          let v=&*self.targets;
          let (Some(notes),Some(models),Some(sorter))=(&v.notes,self.steady.world.visuals.as_ref(),&self.program.sorter)else{return false};
          let feedback=v.signals.feedback.as_ref();
          let mut colors=cg.color_attachments(false).to_vec();
          if let Some(tiles)=feedback{colors.push(attach(&tiles.view,true));}
          let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{
              label:Some("notes by material"),timestamp_writes:None,color_attachments:&[],
              depth_stencil_attachment:Some(w::RenderPassDepthStencilAttachment{view:&notes.sort,
                  depth_ops:Some(w::Operations{load:w::LoadOp::Clear(0.),store:w::StoreOp::Store}),stencil_ops:None}),..Default::default()});
          pass.set_pipeline(sorter);pass.set_bind_group(0,&notes.sorted,&[]);
          pass.draw(0..3,0..1);
          drop(pass);
          let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{
              label:Some("surface from notes"),timestamp_writes:None,color_attachments:&colors,
              depth_stencil_attachment:Some(w::RenderPassDepthStencilAttachment{view:&notes.sort,depth_ops:None,stencil_ops:None}),..Default::default()});
          let mut last=0;
          for range in models.custom_gbuf_ranges(){
              if range.master==last{continue}
              let Some(((_,fill,groups),own))=self.noted(range).zip(notes.groups.get(&range.master))else{continue};
              last=range.master;
              for (i,first) in [0,crate::notes::PLAIN].into_iter().enumerate(){
                  pass.set_pipeline(&fill[i]);pass.set_bind_group(0,&groups[1+i],&[]);pass.set_bind_group(1,&own[i],&[]);
                  pass.draw(0..3,first+range.master..first+range.master+1);
              }
          }
          true
      }
      #[cfg(target_arch="wasm32")]
      {
          let _=(e,cg);
          false
      }
  }
  /// Find out about the light on the thin G-buffer, for `custom_resolve`.
  pub(super) fn record_told_light(&self,e:&mut w::CommandEncoder,cg:&crate::custom_gbuf::CustomGbufTargets,groups:&crate::custom_gbuf::ResolveGroups){
      let Some((_,pipes))=self.program.surface.custom_resolve.get()else{return};
      for (i,pipe) in pipes.iter().enumerate(){
          let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{label:Some(crate::custom_gbuf::LIGHT_PASSES[i].0),timestamp_writes:None,
              color_attachments:&cg.told.color_attachments(i),depth_stencil_attachment:None,..Default::default()});
          pass.set_pipeline(pipe);pass.set_bind_group(0,&groups.light[i],&[]);
          pass.draw(0..3,0..1);
      }
  }
  /// Gather the layers that lie on surfaces, over the finished depth. Later
  /// ones cover earlier ones, so they come in the order of their distance.
  /// Gather the see-through pieces that only cast shadows: see haze_shadow.rs.
  fn record_haze(&self,e:&mut w::CommandEncoder){
      let Some((models,bind))=self.steady.world.visuals.as_ref().zip(self.bind.visuals.as_ref())else{return};
      let Some(mut pass)=self.steady.haze.begin(e)else{return};
      models.bind_model_buffers(&mut pass);
      let mut set=0;
      for draw in models.haze_draws(){
          if set!=draw.custom_master{
              let ready=self.program.custom.get(draw.custom_master).and_then(|a|a.programs.haze())
                  .zip(bind.custom.get(&draw.custom_master).and_then(|b|b.haze.as_ref()));
              let Some((pipe,group))=ready else{continue};
              pass.set_pipeline(pipe);pass.set_bind_group(0,group,&[]);
              set=draw.custom_master;
          }
          pass.draw_indexed(draw.indices.clone(),0,draw.instances.clone());
      }
  }
  /// What lies on the surfaces that `record_custom_gbuf` drew, if anything does.
  pub(super) fn record_surface_layers(&self,e:&mut w::CommandEncoder,cg:&crate::custom_gbuf::CustomGbufTargets,depth_view:&w::TextureView){
      if !cg.layered{return}
      let Some((models,bind))=self.steady.world.visuals.as_ref().zip(self.bind.visuals.as_ref())else{return};
      let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{
          label:Some("layers on surfaces"),
          timestamp_writes:None,
          color_attachments:&cg.layers.color_attachments(),
          depth_stencil_attachment:Some(w::RenderPassDepthStencilAttachment{view:depth_view,depth_ops:None,stencil_ops:None}),
          ..Default::default()
      });
      models.bind_model_buffers(&mut pass);
      let mut set=0;
      for draw in models.surface_layer_draws(){
          if set!=draw.custom_master{
              let ready=self.program.custom.get(draw.custom_master).and_then(|a|a.programs.layer())
                  .zip(bind.custom.get(&draw.custom_master).and_then(|b|b.layer.as_ref()));
              let Some((pipe,group))=ready else{continue};
              pass.set_pipeline(pipe);pass.set_bind_group(0,group,&[]);
              set=draw.custom_master;
          }
          pass.draw_indexed(draw.indices.clone(),0,draw.instances.clone());
      }
  }
  pub(super) fn record_opaque_models(&self,pass:&mut w::RenderPass<'_>,i:usize,share:Share){
      let p=&self.program;let geo=&self.steady.world;let b=&self.bind;
      let Some(((m_vis,_),bind))=geo.visuals.as_ref().zip(p.visuals.as_ref()).zip(b.visuals.as_ref())else{return};
      use crate::visual::Program;
      for (program,kind) in Kind::OPAQUE{
          if !m_vis.draws(program){continue}
          let (Some(pipeline),Some(group))=(p.kind(kind),&bind.kinds[kind as usize]) else{continue};
          pass.set_pipeline(pipeline);pass.set_bind_group(0,&group[i],&[]);
          m_vis.draw_opaque(pass,program,share);
      }
      for range in m_vis.custom_forward_opaque_ranges(){
          let Some((active,cbind))=p.custom.get(range.master).zip(bind.custom.get(&range.master))else{continue};
          let (pipe,bg)=match range.program{
              Program::Plain|Program::Coat=>(active.programs.solid(),cbind.solid.as_ref()),
              Program::Deep=>(active.programs.deep().or_else(||active.programs.solid()),cbind.deep.as_ref().or(cbind.solid.as_ref())),
              Program::Living=>(active.programs.living().or_else(||active.programs.solid()),cbind.living.as_ref().or(cbind.solid.as_ref())),
              Program::Hair=>(active.programs.hair().or_else(||active.programs.solid()),cbind.hair.as_ref().or(cbind.solid.as_ref())),
          };
          let (Some(pipe),Some(bg))=(pipe,bg)else{continue};
          pass.set_pipeline(pipe);pass.set_bind_group(0,&bg[i],&[]);
          m_vis.draw_custom(pass,range,share);
      }
  }
  pub(super) fn record_transparent_models(
      &self,
      pass:&mut w::RenderPass<'_>,
      i:usize,
      base_scene:&opaque::Scenes,
      custom_scenes:&CustomScenes,
      runs:&[(usize,std::ops::Range<u32>)],
  ){
      let p=&self.program;let geo=&self.steady.world;let b=&self.bind;
      let Some(((m,_),bind))=geo.visuals.as_ref().zip(p.visuals.as_ref()).zip(b.visuals.as_ref())else{return};
      let draws=m.transparent_draws_slice();
      if draws.is_empty(){return}
      m.bind_model_buffers(pass);
      // The master and whether it is unlit, or without one the kind.
      let mut active:Option<(u32,bool,Kind)>=None;
      for (k,instances) in runs{
          let draw=&draws[*k];
          let eff=if draw.custom_master!=0
              &&p.custom.get(draw.custom_master).and_then(|a|a.programs.blend(draw.unlit)).is_some()
              &&bind.custom.get(&draw.custom_master).and_then(|cb|cb.blend[usize::from(draw.unlit)].as_ref()).is_some()
              &&custom_scenes.contains_key(&(draw.custom_master,draw.unlit))
          {
              (draw.custom_master,draw.unlit)
          }else{(0,false)};
          let mut kind=Kind::Blend;
          if eff.0==0&&p.kind(Kind::Sheer).is_some(){kind=Kind::blended(draw.program);}
          if active!=Some((eff.0,eff.1,kind)){
              if eff.0==0{
                  let (Some(pipe),Some(bg),Some(sc))=(p.kind(kind),&bind.kinds[kind as usize],&base_scene[usize::from(kind==Kind::Blend)]) else{
                      continue;
                  };
                  pass.set_pipeline(pipe);
                  pass.set_bind_group(0,&bg[i],&[]);
                  pass.set_bind_group(1,sc,&[]);
              }else{
                  let pipe=p.custom.get(eff.0).unwrap().programs.blend(eff.1).unwrap();
                  let bg=&bind.custom.get(&eff.0).unwrap().blend[usize::from(eff.1)].as_ref().unwrap()[i];
                  let sc=&custom_scenes[&eff];
                  pass.set_pipeline(pipe);
                  pass.set_bind_group(0,bg,&[]);
                  pass.set_bind_group(1,sc,&[]);
              }
              active=Some((eff.0,eff.1,kind));
          }
          pass.draw_indexed(draw.indices.clone(),0,instances.clone());
      }
  }
  /// Copies the picture so far for the glass and the bending surfaces that draw over it.
  fn copy_scene(e:&mut w::CommandEncoder,p:&Programs,color:&Image,scene:&Image,levels:&[(w::TextureView,BindGroup)],area:opaque::Area,frosted:bool){
      let Some([x,y,width,height])=area.texels([color.width,color.height])else{return};
      let origin=w::Origin3d{x,y,z:0};
      e.copy_texture_to_texture(w::TexelCopyTextureInfo{origin,..color.texture.as_image_copy()},w::TexelCopyTextureInfo{origin,..scene.texture.as_image_copy()},
          w::Extent3d{width,height,depth_or_array_layers:1});
      // Rough glass reads a blurred scene. Each level is a small pass.
      if frosted{
          let mut size=[color.width,color.height];
          let mut bounds=[x,y,width,height];
          for (k,(view,source)) in levels.iter().enumerate(){
              (bounds,size)=opaque::glass_next(bounds,size);
              let [x,y,width,height]=bounds;
              let partial=width<size[0]||height<size[1];
              let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{label:Some("refraction scene level"),color_attachments:&[attach(view,partial)],..Default::default()});
              if partial{pass.set_scissor_rect(x,y,width,height);}
              pass.set_pipeline(if k==0{&p.scene_first}else{&p.scene_level});pass.set_bind_group(0,source,&[]);pass.draw(0..3,0..1);
          }
      }
  }
  /// Draws the transparent surfaces layer by layer. With `scene`, a copy of the picture and its
  /// blurred levels, each layer but the first has a pass of its own and takes that copy anew.
  #[allow(clippy::too_many_arguments)]
  pub(super) fn record_transparent(
      &self,
      e:&mut w::CommandEncoder,
      i:usize,
      layers:&[opaque::Layer],
      targets:[&Image;4],
      scene:Option<(&Image,&[(w::TextureView,BindGroup)])>,
      base_scene:&opaque::Scenes,
      custom_scenes:&CustomScenes,
      timer:Option<w::RenderPassTimestampWrites<'_>>,
  ){
      let [color,motion,veil,depth]=targets;
      // Without a copy all of them share one pass.
      let passes=layers.chunks(if scene.is_some(){1}else{layers.len().max(1)});
      let last=passes.len().saturating_sub(1);
      for (k,batch) in passes.enumerate(){
          if let Some((scene,levels))=scene.filter(|_|k>0){
              let area=batch[0].copy_after(&layers[k-1]);
              Self::copy_scene(e,&self.program,color,scene,levels,area,batch[0].frosted);
          }
          let timestamp_writes=timer.as_ref().map(|t|w::RenderPassTimestampWrites{query_set:t.query_set,
              beginning_of_pass_write_index:t.beginning_of_pass_write_index.filter(|_|k==0),
              end_of_pass_write_index:t.end_of_pass_write_index.filter(|_|k==last)})
              .filter(|t|t.beginning_of_pass_write_index.is_some()||t.end_of_pass_write_index.is_some());
          let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{label:Some("transparent over the finished opaque scene"),
              timestamp_writes,
              color_attachments:&opaque::transparent_attachments(color,motion,veil,k>0),
              depth_stencil_attachment:Some(w::RenderPassDepthStencilAttachment{view:&depth.view,depth_ops:None,stencil_ops:None}),..Default::default()});
          for layer in batch{self.record_transparent_models(&mut pass,i,base_scene,custom_scenes,&layer.runs);}
      }
  }
  /// The depth of the scene. `share` names the whole pieces of models that it draws.
  fn record_coverage(&self,pass:&mut w::RenderPass<'_>,ids:bool,share:Share,noting:bool){
        let p=&self.program;let r=&self.steady;let b=&self.bind;
        let geo=&r.world;
        let models=geo.visuals.as_ref().zip(p.visuals.as_ref()).zip(b.visuals.as_ref());
        let k=usize::from(ids);
        // Match the forward pass submission order (scenery, instances, models)
        // so equal-depth ties resolve identically between coverage and shading.
        pass.set_pipeline(&p.coverage[k]);pass.set_bind_group(0,&b.coverage[k],&[]);
        pass.set_vertex_buffer(0,geo.fixed.slice(..));pass.set_vertex_buffer(1,geo.instances.buffer.slice(..));pass.set_index_buffer(geo.sorted.slice(..),w::IndexFormat::Uint32);
        pass.draw_indexed_indirect(&geo.commands,0);
        geo.instances.draw(pass,&geo.source,false);
        if let Some(((v,program),bind))=models{
            if ids{
                let mut cur:Option<u32>=None;
                let mut set_id=|pass:&mut w::RenderPass<'_>,master:u32|{
                    let eff=if master!=0
                        &&p.custom.get(master).and_then(|a|a.programs.coverage(1)).is_some()
                        &&bind.custom.get(&master).and_then(|cb|cb.coverage[1].as_ref()).is_some()
                    {master}else{0};
                    if cur!=Some(eff){
                        if eff==0{
                            pass.set_pipeline(&program.coverage[1]);
                            pass.set_bind_group(0,&bind.coverage[1],&[]);
                        }else{
                            let pipe=p.custom.get(eff).unwrap().programs.coverage(1).unwrap();
                            let bg=bind.custom.get(&eff).unwrap().coverage[1].as_ref().unwrap();
                            pass.set_pipeline(pipe);
                            pass.set_bind_group(0,bg,&[]);
                        }
                        cur=Some(eff);
                    }
                };
                use crate::visual::Program;
                for kind in Program::ALL.into_iter().filter(|&k|v.draws(k)){
                    set_id(pass,0);
                    v.draw_opaque(pass,kind,Share::All);
                }
                for range in v.custom_opaque_ranges(){
                    set_id(pass,range.master);
                    v.draw_custom(pass,range,Share::All);
                }
                let trans_draws=v.transparent_draws_slice();
                if !trans_draws.is_empty(){
                    v.bind_model_buffers(pass);
                    for item in trans_draws{
                        set_id(pass,item.custom_master);
                        pass.draw_indexed(item.indices.clone(),0,item.instances.clone());
                    }
                }
            }else{self.record_model_coverage(pass,share,noting)}
        }
  }
  /// The depth of opaque models: whole pieces of `share`, and clustered
  /// placements unless only the late pieces are wanted. With `noting` it leaves
  /// out what `record_notes` draws.
  fn record_model_coverage(&self,pass:&mut w::RenderPass<'_>,share:Share,noting:bool){
        let p=&self.program;
        let models=self.steady.world.visuals.as_ref().zip(p.visuals.as_ref()).zip(self.bind.visuals.as_ref());
        let Some(((v,program),bind))=models else{return};
        use crate::visual::Program;
        let clusters=share!=Share::Late;
        let mut solid=None;
        for kind in Program::ALL{
            if clusters&&v.has_cuts(kind){
                if solid!=Some(false){
                    pass.set_pipeline(&program.coverage[0]);pass.set_bind_group(0,&bind.coverage[0],&[]);
                    solid=Some(false);
                }
                v.draw_cuts(pass,kind);
            }
            if v.has_opaque(kind,false){
                if solid!=Some(true){
                    pass.set_pipeline(&program.solid_coverage);pass.set_bind_group(0,&bind.solid_coverage,&[]);
                    solid=Some(true);
                }
                v.draw_direct(pass,kind,false,share);
            }
            if v.has_opaque(kind,true){
                if solid!=Some(false){
                    pass.set_pipeline(&program.coverage[0]);pass.set_bind_group(0,&bind.coverage[0],&[]);
                    solid=Some(false);
                }
                v.draw_direct(pass,kind,true,share);
            }
        }
        for range in v.custom_opaque_ranges(){
            if noting&&self.noted(range).is_some(){continue}
            let custom_pair=p.custom.get(range.master).zip(bind.custom.get(&range.master));
            if range.masked{
                if let Some((pipe,bg))=custom_pair.and_then(|(a,cb)|a.programs.coverage(0).zip(cb.coverage[0].as_ref())){
                    pass.set_pipeline(pipe);pass.set_bind_group(0,bg,&[]);
                }else{
                    pass.set_pipeline(&program.coverage[0]);pass.set_bind_group(0,&bind.coverage[0],&[]);
                }
            }else if let Some((pipe,bg))=custom_pair.and_then(|(a,cb)|a.programs.solid_coverage().zip(cb.solid_coverage.as_ref())){
                pass.set_pipeline(pipe);pass.set_bind_group(0,bg,&[]);
            }else{
                pass.set_pipeline(&program.solid_coverage);pass.set_bind_group(0,&bind.solid_coverage,&[]);
            }
            v.draw_custom_direct(pass,range,share);
            if clusters&&range.cuts{v.draw_custom_cuts(pass,range);}
        }
  }
  pub(super) fn resize_native_plugins(&mut self){
        if self.native_plugins.is_empty(){return}
        let extent=[self.targets.color.width,self.targets.color.height];
        let gpu=crate::plugin::GpuCtx{device:&self.device,queue:&self.queue,hdr_format:HDR,depth_format:DEPTH,extent,frame_bind_group_layout:&self.program.plugin_frame_layout};
        for plugin in &mut self.native_plugins{
            plugin.resize(&gpu,extent);
        }
  }
  #[allow(clippy::too_many_arguments)]
  pub(super) fn prepare_native_plugins(&mut self,game:&Game,time_seconds:f32,dt:f32,tick:u32,alpha:f32,reset:bool,camera_cut:bool,restart:bool,offline:bool,kept:&[bool]){
        let extent=[self.targets.color.width,self.targets.color.height];
        let frame=*self.frame;
        self.prepare_native_plugins_for_frame(game,&frame,extent,time_seconds,dt,tick,alpha,reset,camera_cut,restart,offline,kept,false);
  }
  /// Plugins marked in `kept` go on from their history, which a film has put in place, even if the
  /// draw starts afresh. With `alone`, no others are prepared.
  #[allow(clippy::too_many_arguments)]
  pub(super) fn prepare_native_plugins_for_frame(&mut self,game:&Game,frame:&Frame,extent:[u32;2],time_seconds:f32,dt:f32,tick:u32,alpha:f32,reset:bool,camera_cut:bool,restart:bool,offline:bool,kept:&[bool],alone:bool){
        if self.native_plugins.is_empty(){return}
        let gpu=crate::plugin::GpuCtx{device:&self.device,queue:&self.queue,hdr_format:HDR,depth_format:DEPTH,extent,frame_bind_group_layout:&self.program.plugin_frame_layout};
        let mut frame_view=crate::plugin::FrameView{
            clip:frame.clip,
            previous_clip:frame.previous,
            inverse_clip:frame.inv_clip,
            eye:frame.eye.truncate(),
            sun_dir:frame.sun.truncate(),
            sun_strength:frame.sun.w,
            weather:frame.weather,
            storm:frame.storm,
            screen:frame.screen,
            time_seconds,
            dt,
            tick,
            alpha,
            gpu_frame:self.frames.wrapping_add(1),
            reset,
            camera_cut,
            restart,
            compact_profile:self.compact,
            offline,
            origin:frame.origin.truncate(),
            project:Some(&game.project),
        };
        for (i,plugin) in self.native_plugins.iter_mut().enumerate(){
            let keeps=kept.get(i)==Some(&true);
            if alone&&!keeps{continue}
            (frame_view.reset,frame_view.restart)=(reset&&!keeps,restart&&!keeps);
            let sim=game.run.plugin_state(plugin.id());
            plugin.prepare(&gpu,sim,&frame_view);
        }
  }
  fn has_native_stage(&self,stage:crate::plugin::RenderStage)->bool{
        self.native_plugins.iter().any(|p|p.stages().contains(&stage))
  }
  fn native_plugins_report(&self)->Value{
        Value::Array(self.native_plugins.iter().enumerate().map(|(idx,plugin)|{
            json!({
                "id":plugin.id(),
                "stages":plugin.stages().iter().map(|s|s.name()).collect::<Vec<_>>(),
                "executedStages":self.journal.native_stages_for(idx),
                "report":plugin.report(),
            })
        }).collect())
  }
  /// Passes shared across every RTT and display view of the frame: vertex
  /// deformation, sun cascades, distant/local/cloud shadows, and DDGI probes.
  /// With `late`, the first view brings the shadows and the bounced light.
  /// A frame that only settles the light has no view, so it gets them here.
  fn record_shared(&mut self,e:&mut w::CommandEncoder,i:usize,tiles_only:bool,late:bool,journal:&mut Journal)->u32{
    let p=&self.program;let r=&self.steady;let v=&self.targets;let b=&self.bind;
    let geo=&r.world;
    let timer=self.clock.as_ref().filter(|c|c.timed()&&self.frame.settings[2]==0);
    let compute=|idx|timer.map(|clock|clock.compute(idx));
    let casters=|e:&mut w::CommandEncoder,journal:&mut Journal|if let Some(v)=geo.visuals.as_ref(){
        if v.casts_cuts(){journal.add(Pass::Casters);}
        journal.part(e,"sunCasters");
        v.encode_casters(e,&r.uniform,compute(crate::timing::Timer::lighting_pair(CASTER_PAIR)));
        journal.end(e);
    };
    // A single picture begins with its cuts, which need nothing of the last one but its depth. The
    // card makes them while it still finishes that picture. The camera's comes first, in the place
    // kept free here: its geometry then runs beside the cut of the casters, which reads what the
    // camera chose. The card has a few queues for compute passes and fills them in turn. A pass
    // that waits for the last picture to end holds up those behind it in its queue, and what
    // plugins do here often waits, as it may read the lights.
    let unlit=tiles_only||self.film.is_some()&&matches!(self.frame.settings[2],4|12);
    let first=late&&!unlit;
    if first{
        self.reel.turn_and_wait(&self.device,e);
        casters(e,journal);
        self.reel.turn(&self.device,e);
    }
    encode_native_plugins(&mut self.native_plugins,crate::plugin::RenderStage::PreCompute,e,&self.device,&self.queue,p,r,&v.depth,&v.motion,&v.color,&b.plugin_frame[i],Some(journal));
    if let Some(models)=geo.visuals.as_ref().filter(|m|m.has_gpu_presentation_sim()){
        journal.add(Pass::Deformation);
        journal.part(e,"deformation");
        models.encode_presentation_sim(e);
        journal.end(e);
    }
    encode_native_plugins(&mut self.native_plugins,crate::plugin::RenderStage::VertexDeform,e,&self.device,&self.queue,p,r,&v.depth,&v.motion,&v.color,&b.plugin_frame[i],Some(journal));
    // Tile-only and ID-only offline passes use the same depth and opacity tests without
    // shading. Restore GI from cold probes on the next radiance sample.
    if unlit{
        // A live view that only looks for its tiles gets its light in the first frame it shows.
        r.transport.skipped.store(self.film.is_none(),std::sync::atomic::Ordering::Relaxed);
        return 0
    }
    encode_native_plugins(&mut self.native_plugins,crate::plugin::RenderStage::PreShadow,e,&self.device,&self.queue,p,r,&v.depth,&v.motion,&v.color,&b.plugin_frame[i],Some(journal));
    if !first{casters(e,journal);}
    self.unlit=late;
    if late{return 0}
    self.record_lamp_shadows(e,journal);
    self.record_sun(e,journal)|self.record_bounce(e,i,journal)
  }
  /// Move the particles of this picture. Those that bounce look for the ground in its depth.
  fn record_flights(&self,e:&mut w::CommandEncoder,k:usize,journal:&mut Journal){
    let p=&self.program;let r=&self.steady;let b=&self.bind;let v=&self.targets;
    let timer=self.clock.as_ref().filter(|c|c.timed()&&self.frame.settings[2]==0);
    journal.part(e,"particles");
    if r.fx.sim_count()>0{journal.add(Pass::Particles)}
    r.fx.record_analytic(&self.device,e,&p.particles,b.simulate.as_ref(),timer,self.frames.wrapping_add(1),self.film.is_some()||k>0);
    let water_records=Self::resolve_water_records(&self.native_plugins,&self.water_records_fallback);
    r.fx.record_stateful(&self.device,e,&p.particles,&r.uniform,&r.transport.acceleration,&v.depth.view,water_records,timer,self.frames.wrapping_add(1),self.film.is_some()||k>0,k==0);
    journal.end(e);
  }
  /// The order of the particles after `record_flights`, and what the surfaces keep from each
  /// other. These need the depth of the opaque scene and nothing that is drawn over it.
  fn record_besides(&self,e:&mut w::CommandEncoder,journal:&mut Journal){
    let p=&self.program;let r=&self.steady;let v=&self.targets;
    let timer=self.clock.as_ref().filter(|c|c.timed()&&self.frame.settings[2]==0);
    let compute=|idx|timer.map(|clock|clock.compute(idx));
    journal.part(e,"particles");
    r.fx.record_order(&self.device,e,&p.particles,&r.uniform);
    journal.end(e);
    self.close(e);
    if self.film.is_none(){
        // The filter samples what the trace stored. Separate passes keep
        // that order explicit and give each its own timer pair.
        journal.add(Pass::Occlusion);
        journal.part(e,"occlusion");
        let (x,y)=(v.contact.width.div_ceil(8),v.contact.height.div_ceil(8));
        dispatch(e,"contact shadow and ambient occlusion",&p.contact_half,&v.contact_pass,x,y,compute(crate::timing::Timer::lighting_pair(0)));
        journal.part(e,"occlusionFilter");
        dispatch(e,"occlusion filter",&p.contact_filter,&v.contact_filter,x,y,compute(crate::timing::Timer::lighting_pair(1)));
        journal.end(e);
    }
  }
  /// The shadow maps of lamps.
  fn record_lamp_shadows(&self,e:&mut w::CommandEncoder,journal:&mut Journal){
    let r=&self.steady;
    let timer=self.clock.as_ref().filter(|c|c.timed()&&self.frame.settings[2]==0);
    if r.local.busy(){
        journal.add(Pass::LocalShadows);
        journal.part(e,"lampShadows");
        r.local.record(e,&r.world,&self.program,&self.bind.local,timer);
        journal.end(e);
    }
  }
  /// The shadow maps of the sun.
  fn record_sun(&self,e:&mut w::CommandEncoder,journal:&mut Journal)->u32{
    let p=&self.program;let r=&self.steady;let b=&self.bind;
    let geo=&r.world;
    let models=geo.visuals.as_ref().zip(p.visuals.as_ref()).zip(b.visuals.as_ref());
    let timer=self.clock.as_ref().filter(|c|c.timed()&&self.frame.settings[2]==0);
    let mut encoded=0u32;
    let render=|idx|timer.map(|clock|clock.render(idx));
    let draw_models_cascade=|pass:&mut w::RenderPass<'_>,level:usize,dynamic:bool|{
        if let Some(((v,program),bind))=models{
            let custom=|master:u32,masked:bool|{
                let (active,cbind)=p.custom.get(master).zip(bind.custom.get(&master))?;
                if masked{
                    active.programs.shadow_cutout(level).zip(cbind.shadow_cutout[level].as_ref())
                }else{
                    active.programs.shadow_opaque(level).zip(cbind.shadow_opaque[level].as_ref())
                }
            };
            let builtin=v.builtin_cascade_draws(level,dynamic);
            if !builtin.is_empty(){
                pass.set_pipeline(&program.shadow[level]);pass.set_bind_group(0,&bind.shadow[level],&[]);
                v.draw_slice(pass,builtin);
            }
            let custom_ranges=v.custom_cascade_ranges(level,dynamic);
            if !custom_ranges.is_empty(){
                let draws=v.cascade_draws_slice(level,dynamic);
                v.bind_model_buffers(pass);
                for range in custom_ranges{
                    let Some((pipe,bg))=custom(range.master,range.masked)else{continue};
                    pass.set_pipeline(pipe);pass.set_bind_group(0,bg,&[]);
                    for item in &draws[range.start..range.end]{
                        pass.draw_indexed(item.indices.clone(),0,item.instances.clone());
                    }
                }
            }
            for run in v.cascade_cuts(level,dynamic){
                let (master,masked)=(run[0].master,run[0].masked);
                let pair=if master==0{Some((&program.shadow[level],&bind.shadow[level]))}else{custom(master,masked)};
                let Some((pipe,bg))=pair else{continue};
                pass.set_pipeline(pipe);pass.set_bind_group(0,bg,&[]);
                v.draw_shadow_cuts(pass,run,None);
            }
        }
    };
    let cells=&self.cells;
    let far_casts=|pass:&mut w::RenderPass<'_>,level:usize|cells.draw_casts(pass,p.ground.as_ref(),level);
    let draw_pair_static=|pass:&mut w::RenderPass<'_>,level:usize|{
        if !r.distant.wind[level]&&(geo.shadow_count>0||geo.instances.count>0){
            pass.set_pipeline(&p.fixed[level]);pass.set_bind_group(0,&b.fixed[level],&[]);
            pass.set_vertex_buffer(0,geo.fixed.slice(..));pass.set_vertex_buffer(1,geo.instances.buffer.slice(..));
            if geo.shadow_count>0{pass.set_index_buffer(geo.shadow.slice(..),w::IndexFormat::Uint32);pass.draw_indexed(0..geo.shadow_count,0,0..1);}
            geo.instances.draw_cascade(pass,&geo.source,level);
        }
        draw_models_cascade(pass,level,false);
        far_casts(pass,level);
    };
    let draw_pair_dynamic=|pass:&mut w::RenderPass<'_>,level:usize|{
        if r.distant.wind[level]&&(geo.shadow_count>0||geo.instances.count>0){
            pass.set_pipeline(&p.fixed[level]);pass.set_bind_group(0,&b.fixed[level],&[]);
            pass.set_vertex_buffer(0,geo.fixed.slice(..));pass.set_vertex_buffer(1,geo.instances.buffer.slice(..));
            if geo.shadow_count>0{pass.set_index_buffer(geo.shadow.slice(..),w::IndexFormat::Uint32);pass.draw_indexed(0..geo.shadow_count,0,0..1);}
            geo.instances.draw_cascade(pass,&geo.source,level);
        }
        draw_models_cascade(pass,level,true);
    };
    for level in 0..2{
        use crate::cascades::Action;
        journal.part(e,crate::timing::PASS_NAMES[1+level]);
        match r.distant.actions[level]{
            Action::Skip=>{}
            Action::Full=>{
                journal.add(Pass::Shadow(level));
                encoded|=1<<(1+level);
                let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{label:Some("sun cascade"),timestamp_writes:render(1+level as u32),color_attachments:&[],
                  depth_stencil_attachment:z_attach_shadow(&r.shadow[level].view),..Default::default()});
                if geo.shadow_count>0||geo.instances.count>0{
                    pass.set_pipeline(&p.fixed[level]);pass.set_bind_group(0,&b.fixed[level],&[]);
                    pass.set_vertex_buffer(0,geo.fixed.slice(..));pass.set_vertex_buffer(1,geo.instances.buffer.slice(..));
                    if geo.shadow_count>0{pass.set_index_buffer(geo.shadow.slice(..),w::IndexFormat::Uint32);pass.draw_indexed(0..geo.shadow_count,0,0..1);}
                    geo.instances.draw_cascade(&mut pass,&geo.source,level);
                }
                draw_models_cascade(&mut pass,level,false);
                draw_models_cascade(&mut pass,level,true);
                far_casts(&mut pass,level);
            }
            Action::BuildStaticAndCompose=>{
                journal.add(Pass::Shadow(level));
                encoded|=1<<(1+level);
                {
                    let static_view=r.distant.static_view(level);
                    let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{label:Some("sun cascade static"),timestamp_writes:render(1+level as u32),color_attachments:&[],
                      depth_stencil_attachment:z_attach_shadow(static_view),..Default::default()});
                    draw_pair_static(&mut pass,level);
                }
                r.distant.copy_static_to_live(e,level,&r.shadow[level].texture,level);
                if r.distant.has_dynamic[level]{
                    let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{label:Some("sun cascade dynamic"),timestamp_writes:None,color_attachments:&[],
                      depth_stencil_attachment:z_load(&r.shadow[level].view),..Default::default()});
                    draw_pair_dynamic(&mut pass,level);
                }
            }
            // Only the wide maps draw in parts.
            Action::ComposeOverStatic|Action::PatchStaticAndCompose=>{
                r.distant.copy_static_to_live(e,level,&r.shadow[level].texture,level);
                if r.distant.has_dynamic[level]{
                    journal.add(Pass::Shadow(level));
                    encoded|=1<<(1+level);
                    let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{label:Some("sun cascade dynamic"),timestamp_writes:render(1+level as u32),color_attachments:&[],
                      depth_stencil_attachment:z_load(&r.shadow[level].view),..Default::default()});
                    draw_pair_dynamic(&mut pass,level);
                }
            }
        }
    }
    journal.end(e);
    if r.distant.due.contains(&true){
        journal.add(Pass::DistantShadows);
        journal.part(e,"shadowDistant");
        r.distant.record(e,geo,p,&b.distant,timer,&far_casts);
        journal.end(e);
    }
    encoded
  }
  /// The shadows of clouds and haze and the update of the bounced light, which needs the shadow
  /// maps of the sun and the lamps. The card can trace it while it works on the pixels of the
  /// surfaces. So it comes after those, or in front of all views when more than one picture
  /// needs it.
  fn record_bounce(&self,e:&mut w::CommandEncoder,i:usize,journal:&mut Journal)->u32{
    let p=&self.program;let r=&self.steady;let b=&self.bind;
    let timer=self.clock.as_ref().filter(|c|c.timed()&&self.frame.settings[2]==0);
    let mut encoded=0u32;
    let compute=|idx|timer.map(|clock|clock.compute(idx));
    if self.frame.cloud_ctrl[0]!=0&&(self.frame.cloud_ctrl[1]!=0||(self.frame.cloud_ctrl[3]&2)!=0){
        journal.add(Pass::CloudShadow);
        journal.part(e,"cloudShadow");
        r.clouds.record_shared(e,&p.clouds,&self.frame,&r.dome,timer);
        journal.end(e);
    }
    if self.frame.haze_ctrl.x>0.{
        journal.add(Pass::HazeShadow);
        journal.part(e,"softShadow");
        self.record_haze(e);
        journal.end(e);
    }
    if self.frame.haze_ctrl.y>0.&&self.frame.cloud_ctrl[1]!=0{r.haze.take_clouds(e,r.clouds.shadow_image());}
    journal.add(Pass::Bounce);
    // A failed build skips one update; the next frame takes the walk.
    #[cfg(not(target_arch="wasm32"))]
    let ready=r.transport.hardware.as_ref().is_none_or(|h|h.build_marked(&self.queue,journal.marks.as_mut()));
    #[cfg(target_arch="wasm32")]
    let ready=true;
    journal.part(e,"giUpdate");
    r.transport.carry(e);
    if ready{encoded|=1<<3;dispatch(e,"multi-bounce DDGI",&p.update,&b.gi[i],r.transport.threads().div_ceil(64),1,compute(3));r.transport.publish(e);}
    else{r.transport.skipped.store(true,std::sync::atomic::Ordering::Relaxed)}
    journal.end(e);
    encoded
  }
  /// `k` is the display view being drawn (`0` carries pass timers). Shared
  /// shadow and probe passes run once via `record_shared` before any view.
  /// Returns a bitmask of main timer passes (`0..10`) encoded for this view.
  /// What closes the picture is recorded by `finish`, if `shown`. Only a
  /// diagnostic view goes to `display` from here.
  #[allow(clippy::too_many_arguments)]
  fn record(&mut self,e:&mut w::CommandEncoder,i:usize,shown:bool,display:Option<&w::TextureView>,cluster_depth:bool,journal:&mut Journal,k:usize)->u32{
    let unlit=std::mem::take(&mut self.unlit);
    let (mut sunless,mut lampless,mut moved)=(unlit,unlit,false);
    let p=&self.program;let r=&self.steady;let v=&self.targets;let b=&self.bind;
    let geo=&r.world;
    let models=geo.visuals.as_ref().zip(p.visuals.as_ref()).zip(b.visuals.as_ref());
    let timer=self.clock.as_ref().filter(|c|c.timed()&&k==0&&self.frame.settings[2]==0);
    let mut encoded=0u32;
    // One view a frame reports cluster demand, in turn, so the three-deep
    // readback ring serves every view's streaming requests.
    let observe=self.ports.len()<2||self.frames as usize%self.ports.len()==k;
    let render=|i|timer.map(|clock|clock.render(i));
    let compute=|i|timer.map(|clock|clock.compute(i));
    let domains=geo.cuts().count();
    let ids=matches!(self.frame.settings[2],4|12);
    let depth_cut=cluster_depth&&!ids&&domains!=0;
    let has_custom_gbuf=!ids&&v.custom_gbuf.is_some()&&geo.visuals.as_ref().is_some_and(|m|m.has_custom_gbuf_draws());
    let behind=geo.visuals.as_ref().map(|m|&m.behind).filter(|b|k==0&&!ids&&b.looks());
    let hide=behind.is_some_and(|b|b.culls());
    let [first,seen]=if hide{[Share::First,Share::Seen]}else{[Share::All;2]};
    let separate_depth=depth_cut||has_custom_gbuf||hide;
    // The list ends between the notes and the surfaces, and the forward pass comes after that.
    let parted=cfg!(not(target_arch="wasm32"))&&has_custom_gbuf;
    #[cfg(not(target_arch="wasm32"))]
    let noting=self.noting&&has_custom_gbuf&&v.notes.is_some();
    #[cfg(target_arch="wasm32")]
    let noting=false;
    // Only what is drawn with notes can come in two draws.
    #[cfg(not(target_arch="wasm32"))]
    let clumped=noting&&depth_cut&&geo.visuals.as_ref().is_some_and(|m|m.custom_gbuf_ranges().iter().all(|r|!r.cuts||!crate::visual::Visuals::may_note(r)||self.noted(r).is_some()));
    #[cfg(target_arch="wasm32")]
    let clumped=false;
    if let Some(c)=geo.visuals.as_ref().and_then(|m|m.cuts.as_ref()){c.by_clumps(clumped);}
    // Keep each timer pair inside a single pass. Splitting its begin and
    // end across passes can lose dispatches on the WebGPU Metal backend.
    journal.part(e,"culling");
    for (cut,source,_) in geo.cuts_with_joints(){
        cut.unpack(&self.device,e,source);
        cut.clear(e,false);
    }
    if let Some(b)=behind{
        b.clear(e);
        // The tiles still hold the depth of the last frame.
        dispatch(e,"coarse depth of the last frame",&p.reduce,&v.reduce,v.wide.width.div_ceil(8),v.wide.height.div_ceil(8),None);
    }
    {
        journal.add(Pass::Visibility);
        encoded|=1<<0;
        let mut pass=e.begin_compute_pass(&w::ComputePassDescriptor{label:Some("cull and refine"),timestamp_writes:compute(0)});
        p.select.encode(&mut pass,&v.select,geo.ranges.len() as u32);
        for (cut,source,joints) in geo.cuts_with_joints(){
            cut.encode(&self.device,&mut pass,&r.uniform,(&v.hiz.view,&v.wide.view),source,joints,false,k);
        }
        if let Some(b)=behind{b.encode(&self.device,&mut pass,&p.behind,&r.uniform,(&v.hiz.view,&v.wide.view),false);}
    }
    if !depth_cut&&observe{for (cut,_) in geo.cuts(){cut.schedule(e)}}
    journal.end(e);
    // Whatever a pass discards from here on is filled again in the same list: see `Reel::turn`.
    self.reel.turn_ahead(&self.device,e);
    // Treat the current depth prepass as the only occlusion authority for
    // streamed surfaces. A moving camera or blocker cannot invalidate it.
    let mut depth=z_attach_scene(&v.depth.view);
    if separate_depth{
        journal.add(Pass::Depth);
        journal.part(e,"depthPrepass");
        let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{label:Some(if depth_cut{"cluster visibility prepass"}else{"depth prepass"}),
            timestamp_writes:render(17),
            color_attachments:&v.depth_attachments(false,parted)[..p.signals.formats().len()],depth_stencil_attachment:z_attach_scene(&v.depth.view),..Default::default()});
        self.record_coverage(&mut pass,false,first,noting);
        drop(pass);
        if noting{self.record_notes(e,Some(first),false,false);}
        // While the card finds out what else is in sight, it draws no pixels of this view. The
        // shadow maps fit in there. Later the geometry of the lamps' maps would come in between
        // when that of the surfaces can go on.
        if std::mem::take(&mut sunless){encoded|=self.record_sun(e,journal);}
        if std::mem::take(&mut lampless){self.record_lamp_shadows(e,journal);}
        if depth_cut||hide{
            if depth_cut{for (cut,_) in geo.cuts(){cut.clear(e,true)}}
            journal.add(Pass::Refine);
            journal.part(e,"pyramid");
            // Split storage-texture writes (hiz, wide) from subsequent sampled reads into
            // separate compute passes to guarantee explicit cross-pass synchronization on Metal/Vulkan.
            dispatch(e,"depth pyramid",&p.pyramid,&v.pyramid,v.hiz.width.div_ceil(8),v.hiz.height.div_ceil(8),None);
            dispatch(e,"coarse depth pyramid",&p.reduce,&v.reduce,v.wide.width.div_ceil(8),v.wide.height.div_ceil(8),None);
            let mut pass=e.begin_compute_pass(&w::ComputePassDescriptor{label:Some("current conservative depth"),timestamp_writes:compute(5)});
            encoded|=1<<5;
            for (cut,source,joints) in geo.cuts_with_joints().filter(|_|depth_cut){
                cut.encode(&self.device,&mut pass,&r.uniform,(&v.hiz.view,&v.wide.view),source,joints,true,k);
            }
            if let Some(b)=behind.filter(|_|hide){b.encode(&self.device,&mut pass,&p.behind,&r.uniform,(&v.hiz.view,&v.wide.view),true);}
            drop(pass);
            if depth_cut&&observe{for (cut,_) in geo.cuts(){cut.schedule(e)}}
        }
        journal.end(e);
        depth.as_mut().unwrap().depth_ops.as_mut().unwrap().load=w::LoadOp::Load;
    }
    if let Some(b)=behind{b.schedule(e);}
    let vis_active=!ids&&self.quality.has(quality::VIS_BUFFER)&&v.vis.is_some()
        &&geo.visuals.as_ref().is_some_and(|m|m.vis_supported&&m.cuts.is_some());
    if vis_active
        && let (Some(vis),Some(cut))=(&v.vis,geo.visuals.as_ref().and_then(|m|m.cuts.as_ref()))
    {
        journal.add(Pass::VisRaster);
        journal.part(e,"geometryRaster");
        vis.encode(e,&p.vis,cut.nodes_end,timer);
        journal.end(e);
    }
    if has_custom_gbuf && let Some(cg)=&v.custom_gbuf{
        journal.add(Pass::CustomGbuf);
        journal.part(e,"customMaterials");
        if hide{
            let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{label:Some("depth of late pieces"),timestamp_writes:None,
                color_attachments:&v.depth_attachments(true,parted)[..p.signals.formats().len()],depth_stencil_attachment:z_load(&v.depth.view),..Default::default()});
            self.record_model_coverage(&mut pass,Share::Late,noting);
        }
        if noting&&(hide||clumped){self.record_notes(e,hide.then_some(Share::Late),true,clumped);}
        // The notes above and the surfaces below each take about as long to encode as all other
        // lists together. The depth passes keep their images for this: see `Reel::turn`.
        if parted{self.reel.turn(&self.device,e);}
        self.record_custom_gbuf(e,cg,&v.depth.view,seen,noting);
        journal.end(e);
        // The layers wait for the surfaces, and the card starts passes that draw in order. In front
        // of the layers, the geometry of the lamps' shadows doesn't wait along.
        if unlit{
            if std::mem::take(&mut lampless){self.record_lamp_shadows(e,journal);}
            encoded|=self.record_bounce(e,i,journal);
        }
        journal.part(e,"customLayers");
        self.record_surface_layers(e,cg,&v.depth.view);
        journal.end(e);
        // The card can't draw into a depth that something still reads. The passes of the light on
        // the surfaces don't, so the particles move beside them. Only what plugins draw is missing.
        if self.frame.settings[2]==0&&!self.native_plugins.iter().any(|p|p.stops_particles()){
            self.record_flights(e,k,journal);
            moved=true;
        }
        if !ids{
            journal.part(e,"customLight");
            self.record_told_light(e,cg,&cg.resolve_groups[i]);
            journal.end(e);
        }
    }
    else if unlit{
        if lampless{self.record_lamp_shadows(e,journal);}
        if sunless{encoded|=self.record_sun(e,journal);}
        encoded|=self.record_bounce(e,i,journal);
    }
    // The air needs the lights alone. Here it runs beside the light on the surfaces, and
    // transparent surfaces get the air of this picture.
    if self.frame.air_counts[3]!=0{
        journal.add(Pass::Volume);
        journal.part(e,"fog");
        let [x,y,z]=r.medium.size;
        {
            let mut pass=e.begin_compute_pass(&w::ComputePassDescriptor{label:Some("volumetric inject"),timestamp_writes:compute(16)});
            pass.set_pipeline(&p.medium);
            pass.set_bind_group(0,&b.medium[i],&[]);
            // Without a depth prepass the tiles hold what the last frame showed.
            pass.set_bind_group(1,&v.air_behind[(depth_cut||hide)as usize],&[]);
            pass.dispatch_workgroups(x.div_ceil(4),y.div_ceil(4),z.div_ceil(4));
        }
        dispatch(e,"volumetric integrate",&p.medium_integrate,&b.medium_integrate[i],x.div_ceil(8),y.div_ceil(8),None);
        journal.end(e);
    }
    let mut besides=false;let mut glow=false;
    let glossy=p.glossy.as_ref().zip(v.glossy.as_ref()).filter(|_|self.frame.occlusion_range.w>0.&&!ids);
    // Skin light also holds the notes of glossy surfaces.
    let light_kept=self.frame.shading[1]&1!=0||glossy.is_some();
    {
        journal.add(Pass::Forward);
        journal.part(e,"forward");
        encoded|=1<<4;
        let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{label:Some("sky and forward"),timestamp_writes:render(4),
            color_attachments:&v.forward_attachments(separate_depth,light_kept,!ids&&self.frame.settings[2]==0)[..p.signals.formats().len()],depth_stencil_attachment:depth,..Default::default()});
        if !separate_depth{self.record_coverage(&mut pass,ids,Share::All,false);}
        // Pieces that came into sight since the last frame.
        else if hide&&!has_custom_gbuf{self.record_model_coverage(&mut pass,Share::Late,false);}
        if !ids{
        self.record_scenery(&mut pass,i);
        self.record_opaque_models(&mut pass,i,seen);
        if has_custom_gbuf
            && let (Some(cg),Some(resolve_pipe))=(&v.custom_gbuf,p.surface.custom_resolve_ready_pipe())
        {
            pass.set_pipeline(resolve_pipe);
            pass.set_bind_group(0,&cg.resolve_groups[i].resolve,&[]);
            pass.draw(0..3,0..1);
        }
        if vis_active
            && let (Some(vis),Some(program))=(&v.vis,p.kind(Kind::Resolve))
        {
            pass.set_pipeline(program);
            pass.set_bind_group(0,&vis.resolve_bg[i],&[]);
            pass.draw_indirect(&vis.resolve_args,0);
        }
        self.cells.draw(&mut pass,&self.queue,&self.frame,self.sun_maps(r,p),&self.bind.plugin_frame[i],p.ground.as_ref(),self.ground_lamps());
        if self.has_native_stage(crate::plugin::RenderStage::Opaque){
            drop(pass);
            encode_native_plugins(&mut self.native_plugins,crate::plugin::RenderStage::Opaque,e,&self.device,&self.queue,p,r,&v.depth,&v.motion,&v.color,&b.plugin_frame[i],Some(journal));
            journal.part(e,"forward");
            pass=e.begin_render_pass(&w::RenderPassDescriptor{label:Some("sky and forward continuation"),timestamp_writes:None,
                color_attachments:&v.continue_forward_attachments(light_kept,self.frame.settings[2]==0)[..p.signals.formats().len()],
                depth_stencil_attachment:z_load(&v.depth.view),..Default::default()});
        }
        pass.set_pipeline(&p.sky);pass.set_bind_group(0,&b.sky,&[]);pass.draw(0..3,0..1);
        if let Some((programs,targets))=glossy{
            drop(pass);
            // The card has little else to draw until the reflections are traced.
            encoded|=self.glow_ahead(e,i,shown,journal,render(8));glow=true;
            journal.add(Pass::Glossy);
            journal.part(e,"reflectionRays");
            targets.record(e,programs,i,&v.color.view,compute(crate::timing::Timer::lighting_pair(12)),false);
            // Transparent surfaces go on over the result.
            journal.part(e,"forward");
            pass=e.begin_render_pass(&w::RenderPassDescriptor{label:Some("sky and forward after reflections"),timestamp_writes:None,
                color_attachments:&v.continue_forward_attachments(self.frame.shading[1]&1!=0,self.frame.settings[2]==0)[..p.signals.formats().len()],
                depth_stencil_attachment:z_load(&v.depth.view),..Default::default()});
        }
        if let Some(((m,_),_))=models{
            // Transparent surfaces end the pass here. They draw over the
            // finished opaque scene, read its depth, and note in the veil what
            // they hide of it. Glass in view also gets a copy of its colour.
            let through=!m.transparent_draws_slice().is_empty();
            let refract=through&&self.quality.has(quality::REFRACTION)&&m.refractive();
            // Light spreads under skin before anything transparent draws
            // over it, and before glass takes its copy of the scene.
            let spread=p.skin.as_ref().zip(v.skin.as_ref()).filter(|_|self.frame.shading[1]&1!=0);
            if through||spread.is_some(){
                drop(pass);
                if let Some((filter,inputs))=spread{
                    journal.add(Pass::Subsurface);
                    journal.part(e,"skin");
                    let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{label:Some("skin diffusion"),
                        timestamp_writes:render(crate::timing::Timer::lighting_pair(5)),
                        color_attachments:&[attach(&v.color.view,true)],..Default::default()});
                    pass.set_pipeline(filter);pass.set_bind_group(0,inputs,&[]);pass.draw(0..3,0..1);
                }
                self.reel.turn(&self.device,e);
                if refract{
                    journal.add(Pass::Refraction);
                    journal.part(e,"refraction");
                    if let Some(first)=m.transparent_layers().first(){Self::copy_scene(e,p,&v.color,&v.scene,&v.scene_levels,first.area,first.frosted);}
                }
                if through{
                // Transparent surfaces only read the depth, so all this runs beside them.
                if self.frame.settings[2]==0{
                    if !std::mem::replace(&mut moved,true){self.record_flights(e,k,journal);}
                    self.record_besides(e,journal);besides=true;
                }
                v.veiled.set(true);
                journal.part(e,"transparent");
                if !refract{journal.add(Pass::Transparent);}
                self.record_transparent(e,i,m.transparent_layers(),[&v.color,&v.motion,&v.veil,&v.depth],refract.then_some((&v.scene,&v.scene_levels[..])),
                    &v.refract,&v.custom_refract,render(crate::timing::Timer::lighting_pair(4)));
                }
            }
        }
        }
    }
    journal.end(e);
    if !glow{encoded|=self.glow_ahead(e,i,shown,journal,render(8));}
    self.reel.turn(&self.device,e);
    // The coverage test has written every pixel's tile request by now.
    // Every view adds its own; the last one reads them back.
    // A film reads them after its `tilesOnly` draws instead.
    if self.film.is_none()&&let (Some(requests),Some(gather))=(v.signals.feedback.as_ref(),p.gather.as_ref()){
        journal.part(e,"tileRequests");
        r.materials.tiles.encode(&self.device,&self.queue,e,gather,&requests.view,[requests.width,requests.height],crate::materials::tiles::STRIDE,compute(crate::timing::Timer::lighting_pair(6)),k==0,k+1>=self.ports.len());
        journal.end(e);
    }
    if !journal.draws_transparent()&&v.veiled.replace(false){
        journal.part(e,"transparent");
        e.begin_render_pass(&w::RenderPassDescriptor{label:Some("clear transparent veil"),color_attachments:&[attach(&v.veil.view,false)],..Default::default()});
        journal.end(e);
    }
    if !depth_cut&&!hide{journal.add(Pass::Pyramid);journal.part(e,"pyramid");encoded|=1<<5;dispatch(e,"occlusion history",&p.pyramid,&v.pyramid,v.hiz.width.div_ceil(8),v.hiz.height.div_ceil(8),compute(5));journal.end(e);}
    if self.frame.settings[2]==0{
        if !moved{self.record_flights(e,k,journal);}
        if !besides{self.record_besides(e,journal);}
        if !r.transport.compact && v.signals.indirect.is_some() && self.frame.settings[3]!=3 {
            let (sx,sy)=(v.ssgi.width.div_ceil(8),v.ssgi.height.div_ceil(8));
            journal.part(e,"screenBounce");
            dispatch(e,"screen-space near-field GI",&p.ssgi_half,&v.ssgi_pass[i],sx,sy,None);
            dispatch(e,"SSGI bilateral filter",&p.ssgi_filter,&v.ssgi_filter,sx,sy,None);
            journal.end(e);
        }
        if self.frame.cloud_ctrl[0]!=0{
            journal.add(Pass::Clouds);
            journal.part(e,"clouds");
            v.clouds.record(e,&p.clouds,i,timer);
            journal.end(e);
        }
        let aloft=self.particle_layer(shown).is_some();
        let volumes=gas::draw(&self.device,p,r,&v.depth,&v.water,&v.veil,aloft);
        {
            journal.add(Pass::Compose);
            journal.part(e,"atmosphere");
            encoded|=1<<6;
            // Draw into the same HDR attachment to preserve tile memory and
            // retain the scene distance channel for temporal reconstruction.
            let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{label:Some("contact, atmosphere, water and particles"),timestamp_writes:render(6),
                color_attachments:&[attach(&v.water.view,false)],..Default::default()});
            pass.set_pipeline(&p.compose);pass.set_bind_group(0,&v.compose[i],&[]);pass.set_bind_group(1,&v.compose_indirect,&[]);pass.draw(0..3,0..1);
            #[cfg(any(test,feature="path-tracer"))]if self.path.shown(){self.path.draw(&mut pass)}
            if !aloft&&let Some(g)=&volumes{g.record(&mut pass);}
            if !aloft&&r.fx.airborne()&&let (Some(dust),Some(scene_pipe))=(v.dust.as_ref(),p.particles.scene_pipeline(&self.device,r.fx.look(p.detail))){
                pass.set_pipeline(scene_pipe);pass.set_bind_group(0,&dust.scene,&[]);
                r.fx.draw(&mut pass);
            }
        }
        journal.end(e);
        #[cfg(any(test,feature="path-tracer"))]let aside=self.path.set_aside(&mut self.native_plugins);
        encode_native_plugins(&mut self.native_plugins,crate::plugin::RenderStage::SkyAndAtmosphere,e,&self.device,&self.queue,p,r,&v.depth,&v.motion,&v.water,&b.plugin_frame[i],Some(journal));
        encode_native_plugins(&mut self.native_plugins,crate::plugin::RenderStage::Water,e,&self.device,&self.queue,p,r,&v.depth,&v.motion,&v.water,&b.plugin_frame[i],Some(journal));
        encode_native_plugins(&mut self.native_plugins,crate::plugin::RenderStage::Translucent,e,&self.device,&self.queue,p,r,&v.depth,&v.motion,&v.water,&b.plugin_frame[i],Some(journal));
        #[cfg(any(test,feature="path-tracer"))]self.path.put_back(&mut self.native_plugins,aside);
        journal.part(e,"handsAndWeapons");
        self.record_viewmodel(e,i,&v.water.view,false);
        journal.end(e);
        encode_native_plugins(&mut self.native_plugins,crate::plugin::RenderStage::PostLinear,e,&self.device,&self.queue,p,r,&v.depth,&v.motion,&v.water,&b.plugin_frame[i],Some(journal));
        if let Some(plan)=&v.custom.plan{for n in 0..plan.resources.len(){journal.add(Pass::Program(n))}}
        journal.part(e,"screenPrograms");
        v.custom.record(&p.graph,e,&v.water,timer);
        journal.end(e);
        if let Some(layer)=v.particles.as_ref().filter(|_|aloft){journal.add(Pass::ParticleLayer);journal.part(e,"particles");layer.draw(e,&self.device,p,r,v.dust.as_ref(),i,volumes.as_ref());journal.end(e);}
        self.reel.turn(&self.device,e);
    }else{
        self.record_viewmodel(e,i,&v.color.view,ids);
        self.close(e);
        if let Some(display)=display{journal.add(Pass::Debug);self.present(e,"diagnostic output",&p.present,&v.post.debug,display,k,None);}
    }
    encoded
  }
  /// The particles in the air, if this picture draws them after it is resolved.
  fn particle_layer(&self,shown:bool)->Option<&ParticleLayer>{
    self.targets.particles.as_ref().and_then(|v|v.wanted(shown&&self.quality.anti_aliasing.temporal()&&(self.steady.fx.airborne()||self.steady.world.gas.as_ref().is_some_and(|g|g.active()))))
  }
  /// Take the glow from the last picture, if there is one that this one goes on from.
  /// See bloom.rs.
  fn glow_ahead(&self,e:&mut w::CommandEncoder,i:usize,shown:bool,journal:&mut Journal,times:Option<w::RenderPassTimestampWrites<'_>>)->u32{
    let f=&self.frame;let v=&self.targets;
    v.bloom.forget();
    if !shown||f.display[3].z<=0.||f.settings[1]!=0||f.settings[2]!=0||f.motion_ctrl.w>0.||f.motion_blur()||!self.quality.anti_aliasing.temporal()||self.film.is_some(){return 0}
    let aloft=v.aloft.as_ref().zip(v.particles.as_ref()).filter(|(_,layer)|!layer.idle.get());
    journal.add(Pass::Glow);
    journal.part(e,"glow");
    v.bloom.ahead(e,&self.program.bloom,aloft.map_or(&v.glow[i],|(groups,_)|&groups.glow[i]),times);
    journal.end(e);
    1<<8
  }
  /// Whether the last pass can lay the particles over the picture itself, because
  /// nothing before it asks for a picture that has them.
  fn lays_last(&self,k:usize)->bool{
    let f=&self.frame;let history=&self.targets.history[0];
    k==0&&self.ports.is_empty()&&self.film.is_none()&&[self.config.width,self.config.height]==[history.width,history.height]
        &&f.settings[2]==0&&!f.uses_lens()&&f.aux.x<=0.&&f.display[4].z<=0.5&&(f.display[3].z<=0.||self.targets.bloom.is_ready())
        &&!self.native_plugins.iter().any(|p|p.stages().contains(&crate::plugin::RenderStage::Overlay)&&p.draws_overlay())
  }
  /// Make a picture for the display of what `record` drew: put it together over
  /// time, blur, grade. Offline samples stay in scene-linear HDR. Never apply
  /// the player reconstruction filter, auto-upscaling or approximate lens blur
  /// to them. Returns the passes with a timer, like `record`.
  fn finish(&mut self,e:&mut w::CommandEncoder,i:usize,display:&w::TextureView,journal:&mut Journal,k:usize)->u32{
        let p=&self.program;let r=&self.steady;let v=&self.targets;let b=&self.bind;
        let timer=self.clock.as_ref().filter(|c|c.timed()&&k==0);
        let render=|i|timer.map(|clock|clock.render(i));
        let last_pass=||render(9).or_else(||self.clock.as_ref().filter(|_|k==0)?.closing(0));
        let aloft=self.particle_layer(true).is_some();let last=self.lays_last(k);
        let mut encoded=1<<7;
        journal.part(e,"reconstruct");
        if self.path_resolve(e,&v.resolved().view,&v.history[i].view){
            // A traced picture has no motion to follow and no edges to smooth.
        }else if self.quality.anti_aliasing.temporal(){
            journal.add(Pass::Temporal);
            let holding=r.world.visuals.as_ref().is_some_and(|v|v.has_any_viewmodel());
            quad(e,"motion reprojection and upscale",p.temporal.of(self.frame.lens.w,holding),&v.taa[i],&v.history[i].view,render(7));
        }else{
            journal.add(Pass::Spatial);
            quad(e,"spatial resolve",&p.spatial,&v.spatial,&v.history[i].view,render(7));
        }
        let layer=v.particles.as_ref().filter(|l|aloft&&l.drawn.take());
        let last=layer.zip(v.aloft.as_ref()).filter(|_|last);
        let shown=if let (Some(layer),None)=(layer,last){
            journal.add(Pass::ParticleOverlay);
            journal.part(e,"particles");
            layer.lay(e,p,&v.history,i)
        }else{i};
        v.bare.set(last.is_some());
        v.shown.set(shown);
        let src_idx=if self.frame.motion_blur(){
            journal.part(e,"motionBlur");
            dispatch(e,"velocity tile max",&p.vel_tile,&v.post.vel_tile_bg[shown],v.post.vel_tile.width,v.post.vel_tile.height,None);
            dispatch(e,"velocity neighbor max",&p.vel_neighbor,&v.post.vel_neighbor_bg,v.post.vel_max.width.div_ceil(8),v.post.vel_max.height.div_ceil(8),None);
            quad(e,"reconstruction motion blur",&p.motion_blur,&v.post.mb_bg[shown],&v.post.blur.view,None);
            2
        }else{shown};
        journal.end(e);
        if self.frame.optics.x>0.{
            journal.part(e,"depthOfField");
            quad(e,"dof prefilter",&p.dof_prefilter,&v.post.dof_pre_bg[src_idx],&v.post.dof_coc.view,None);
            dispatch(e,"dof near dilate",&p.dof_dilate,&v.post.dof_dilate_bg,v.post.dof_near_tile.width.div_ceil(8),v.post.dof_near_tile.height.div_ceil(8),None);
            let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{label:Some("two-layer bokeh dof"),timestamp_writes:None,
                color_attachments:&[attach(&v.post.dof_near.view,false),attach(&v.post.dof_far.view,false)],..Default::default()});
            pass.set_pipeline(&p.dof_bokeh);pass.set_bind_group(0,&v.post.dof_bokeh_bg,&[]);pass.draw(0..3,0..1);
        }
        if self.frame.display[3].z>0.&&v.bloom.record(e,&p.bloom,&v.post.filter[src_idx],render(8)){
            journal.add(Pass::Bloom);
            journal.part(e,"bloom");
            encoded|=1<<8;
        }
        if self.frame.display[4].z>0.5{
            journal.part(e,"exposure");
            dispatch(e,"luminance histogram",&p.hist_build,&v.post.hist[src_idx],v.history[i].width.div_ceil(32),v.history[i].height.div_ceil(32),None);
            dispatch(e,"exposure adaptation",&p.hist_adapt,&v.post.adapt,1,1,None);
        }
        journal.end(e);
        let overlay_color=match src_idx{0=>&v.history[0],1=>&v.history[1],_=>&v.post.blur};
        encode_native_plugins(&mut self.native_plugins,crate::plugin::RenderStage::Overlay,e,&self.device,&self.queue,p,r,&v.depth,&v.motion,overlay_color,&b.plugin_frame[i],Some(journal));
        encoded|=1<<9;
        journal.part(e,"transfer");
        if let Some((layer,groups))=last{
            journal.add(Pass::PresentAloft);
            let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{label:Some("color grade and transfer"),timestamp_writes:last_pass(),
                color_attachments:&[attach(display,false),attach(&layer.open[i].view,false)],..Default::default()});
            pass.set_pipeline(&p.present_aloft);pass.set_bind_group(0,&groups.present[i],&[]);pass.draw(0..3,0..1);
        }else{
            journal.add(Pass::Present);
            self.present(e,"color grade and transfer",&p.present,&v.post.out[src_idx],display,k,last_pass());
        }
        journal.end(e);
        encoded
  }
  /// The image that the last frame went on to display, with its particles.
  fn shown_image(&self)->&Image{
    let v=&self.targets;
    if v.bare.take()&&let Some(layer)=&v.particles{
        let mut e=self.device.create_command_encoder(&w::CommandEncoderDescriptor{label:Some("particles over the last picture")});
        v.shown.set(layer.lay(&mut e,&self.program,&v.history,v.shown.get()));
        self.queue.submit([e.finish()]);
    }
    &v.history[v.shown.get()]
  }
  /// From here on a picture only works on its own pixels. The next one may
  /// already write what the passes before this read, and with that begin.
  fn close(&self,e:&mut w::CommandEncoder){
    let r=&self.steady;
    e.copy_buffer_to_buffer(&r.uniform,0,&r.closing,0,r.uniform.size());
  }
  /// Dedicated first-person viewmodel pass rendered into `target` (`v.water` in normal
  /// frames, `v.color` in debug views) with an isolated Reverse-Z depth buffer so held
  /// equipment never clips into world walls while self-occluding accurately.
  fn record_viewmodel(&self,e:&mut w::CommandEncoder,i:usize,target:&w::TextureView,ids:bool){
    if !self.viewmodel_active{return}
    let p=&self.program;let r=&self.steady;let v=&self.targets;let b=&self.bind;
    let Some(vm_depth)=&v.viewmodel_depth else{return};
    let Some(((models,program),bind))=r.world.visuals.as_ref().zip(p.visuals.as_ref()).zip(b.visuals.as_ref()) else{return};
    let Some(vm_bind)=bind.viewmodel.as_deref() else{return};
    if !models.has_viewmodel_draws(){return}
    use crate::visual::Program;
    let record_depth_prepass=|pass:&mut w::RenderPass<'_>|{
        // 1. Reverse-Z depth prepass into isolated viewmodel_depth (solid & masked).
        let mut solid=None;
        for kind in Program::ALL{
            if models.has_viewmodel_opaque(kind,false){
                if solid!=Some(true){
                    pass.set_pipeline(&program.solid_coverage);pass.set_bind_group(0,&vm_bind.solid_coverage,&[]);
                    solid=Some(true);
                }
                models.draw_viewmodel_direct(pass,kind,false);
            }
            if models.has_viewmodel_opaque(kind,true){
                if solid!=Some(false){
                    pass.set_pipeline(&program.coverage[0]);pass.set_bind_group(0,&vm_bind.coverage[0],&[]);
                    solid=Some(false);
                }
                models.draw_viewmodel_direct(pass,kind,true);
            }
        }
        let vm_custom_ranges=models.custom_viewmodel_opaque_ranges();
        if !vm_custom_ranges.is_empty(){
            let draws=models.viewmodel_opaque_draws_slice();
            models.bind_model_buffers(pass);
            for range in vm_custom_ranges{
                let custom_pair=p.custom.get(range.master).zip(vm_bind.custom.get(&range.master));
                if range.masked{
                    if let Some((pipe,bg))=custom_pair.and_then(|(a,cb)|a.programs.coverage(0).zip(cb.coverage[0].as_ref())){
                        pass.set_pipeline(pipe);pass.set_bind_group(0,bg,&[]);
                    }else{
                        pass.set_pipeline(&program.coverage[0]);pass.set_bind_group(0,&vm_bind.coverage[0],&[]);
                    }
                }else if let Some((pipe,bg))=custom_pair.and_then(|(a,cb)|a.programs.solid_coverage().zip(cb.solid_coverage.as_ref())){
                    pass.set_pipeline(pipe);pass.set_bind_group(0,bg,&[]);
                }else{
                    pass.set_pipeline(&program.solid_coverage);pass.set_bind_group(0,&vm_bind.solid_coverage,&[]);
                }
                for item in &draws[range.start..range.end]{
                    pass.draw_indexed(item.indices.clone(),0,item.instances.clone());
                }
            }
        }
    };
    let has_vm_custom_gbuf=!ids
        &&v.custom_gbuf.as_ref().is_some_and(|cg|cg.vm_resolve_groups.len()>i)
        &&models.has_viewmodel_custom_gbuf_draws()
        &&p.surface.custom_resolve_ready_pipe().is_some();
    if has_vm_custom_gbuf{
        // Pass 1: Reverse-Z viewmodel depth prepass storing isolated vm_depth (loads target/motion intact).
        {
            let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{
                label:Some("first-person viewmodel depth"),
                timestamp_writes:None,
                color_attachments:&v.viewmodel_attachments(target,false)[..p.signals.formats().len()],
                depth_stencil_attachment:Some(w::RenderPassDepthStencilAttachment{
                    view:&vm_depth.view,
                    depth_ops:Some(w::Operations{load:w::LoadOp::Clear(0.),store:w::StoreOp::Store}),
                    stencil_ops:None,
                }),
                ..Default::default()
            });
            record_depth_prepass(&mut pass);
        }
        // Pass 2: Reuse Targets.custom_gbuf (free after Pass::Compose / Pass::Forward) for custom viewmodels.
        if let Some(cg)=&v.custom_gbuf{
            let gbuf_ranges=models.custom_viewmodel_gbuf_ranges();
            let draws=models.viewmodel_opaque_draws_slice();
            let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{
                label:Some("viewmodel custom material gbuffer"),
                timestamp_writes:None,
                color_attachments:&cg.color_attachments(false),
                depth_stencil_attachment:Some(w::RenderPassDepthStencilAttachment{
                    view:&vm_depth.view,
                    depth_ops:None,
                    stencil_ops:None,
                }),
                ..Default::default()
            });
            models.bind_model_buffers(&mut pass);
            for range in gbuf_ranges{
                let Some((active,cbind))=p.custom.get(range.master).zip(vm_bind.custom.get(&range.master))else{continue};
                let (Some(pipe),Some(bg))=(active.programs.gbuf_model(),cbind.gbuf_model.as_ref())else{continue};
                pass.set_pipeline(pipe);pass.set_bind_group(0,bg,&[]);
                for item in &draws[range.start..range.end]{
                    pass.draw_indexed(item.indices.clone(),0,item.instances.clone());
                }
            }
            drop(pass);
            self.record_told_light(e,cg,&cg.vm_resolve_groups[i]);
        }
    }
    let glossy=p.glossy.as_ref().zip(v.glossy.as_ref()).filter(|(_,g)|self.frame.occlusion_range.w>0.&&!ids&&g.holds());
    let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{
        label:Some("first-person viewmodel"),
        timestamp_writes:None,
        color_attachments:&v.viewmodel_attachments(target,glossy.is_some())[..p.signals.formats().len()],
        depth_stencil_attachment:Some(w::RenderPassDepthStencilAttachment{
            view:&vm_depth.view,
            depth_ops:Some(w::Operations{
                load:if has_vm_custom_gbuf{w::LoadOp::Load}else{w::LoadOp::Clear(0.)},
                store:if glossy.is_some(){w::StoreOp::Store}else{w::StoreOp::Discard},
            }),
            stencil_ops:None,
        }),
        ..Default::default()
    });
    if ids{
        let mut cur:Option<u32>=None;
        let mut set_id=|pass:&mut w::RenderPass<'_>,master:u32|{
            let eff=if master!=0
                &&p.custom.get(master).and_then(|a|a.programs.coverage(1)).is_some()
                &&vm_bind.custom.get(&master).and_then(|cb|cb.coverage[1].as_ref()).is_some()
            {master}else{0};
            if cur!=Some(eff){
                if eff==0{
                    pass.set_pipeline(&program.coverage[1]);pass.set_bind_group(0,&vm_bind.coverage[1],&[]);
                }else{
                    let pipe=p.custom.get(eff).unwrap().programs.coverage(1).unwrap();
                    let bg=vm_bind.custom.get(&eff).unwrap().coverage[1].as_ref().unwrap();
                    pass.set_pipeline(pipe);pass.set_bind_group(0,bg,&[]);
                }
                cur=Some(eff);
            }
        };
        models.bind_model_buffers(&mut pass);
        let builtin=models.builtin_viewmodel_opaque_draws();
        if !builtin.is_empty(){
            set_id(&mut pass,0);
            for item in builtin{pass.draw_indexed(item.indices.clone(),0,item.instances.clone());}
        }
        let vm_opaque=models.viewmodel_opaque_draws_slice();
        for range in models.custom_viewmodel_opaque_ranges(){
            set_id(&mut pass,range.master);
            for item in &vm_opaque[range.start..range.end]{pass.draw_indexed(item.indices.clone(),0,item.instances.clone());}
        }
        for item in models.viewmodel_transparent_draws_slice(){
            set_id(&mut pass,item.custom_master);
            pass.draw_indexed(item.indices.clone(),0,item.instances.clone());
        }
        return;
    }
    if !has_vm_custom_gbuf{
        record_depth_prepass(&mut pass);
    }
    // 2. Opaque viewmodel PBR shading (CompareFunction::Equal against viewmodel_depth).
    for (program,kind) in Kind::OPAQUE{
        if !models.uses_viewmodel(program){continue}
        let (Some(pipeline),Some(group))=(p.kind(kind),&vm_bind.kinds[kind as usize]) else{continue};
        pass.set_pipeline(pipeline);pass.set_bind_group(0,&group[i],&[]);
        models.draw_viewmodel_opaque(&mut pass,program);
    }
    let vm_fwd_ranges=if has_vm_custom_gbuf{
        models.custom_viewmodel_forward_opaque_ranges()
    }else{
        models.custom_viewmodel_opaque_ranges()
    };
    if !vm_fwd_ranges.is_empty(){
        let draws=models.viewmodel_opaque_draws_slice();
        models.bind_model_buffers(&mut pass);
        for range in vm_fwd_ranges{
            let Some((active,cbind))=p.custom.get(range.master).zip(vm_bind.custom.get(&range.master))else{continue};
            let (pipe,bg)=match range.program{
                Program::Plain|Program::Coat=>(active.programs.solid(),cbind.solid.as_ref()),
                Program::Deep=>(active.programs.deep().or_else(||active.programs.solid()),cbind.deep.as_ref().or(cbind.solid.as_ref())),
                Program::Living=>(active.programs.living().or_else(||active.programs.solid()),cbind.living.as_ref().or(cbind.solid.as_ref())),
                Program::Hair=>(active.programs.hair().or_else(||active.programs.solid()),cbind.hair.as_ref().or(cbind.solid.as_ref())),
            };
            let (Some(pipe),Some(bg))=(pipe,bg)else{continue};
            pass.set_pipeline(pipe);pass.set_bind_group(0,&bg[i],&[]);
            for item in &draws[range.start..range.end]{
                pass.draw_indexed(item.indices.clone(),0,item.instances.clone());
            }
        }
    }
    if has_vm_custom_gbuf
        && let (Some(cg),Some(resolve_pipe))=(&v.custom_gbuf,p.surface.custom_resolve_ready_pipe())
    {
        pass.set_pipeline(resolve_pipe);
        pass.set_bind_group(0,&cg.vm_resolve_groups[i].resolve,&[]);
        pass.draw(0..3,0..1);
    }
    // 3. Transparent viewmodel shading (read-only GreaterEqual against viewmodel_depth).
    let vm_trans=models.viewmodel_transparent_draws_slice();
    if let Some((programs,targets))=glossy{
        drop(pass);
        targets.record(e,programs,i,target,None,true);
        if vm_trans.is_empty(){return}
        pass=e.begin_render_pass(&w::RenderPassDescriptor{
            label:Some("first-person viewmodel after reflections"),
            timestamp_writes:None,
            color_attachments:&v.viewmodel_attachments(target,false)[..p.signals.formats().len()],
            depth_stencil_attachment:z_load(&vm_depth.view),
            ..Default::default()
        });
    }
    if !vm_trans.is_empty(){
        models.bind_model_buffers(&mut pass);
        let mut active_master:Option<u32>=None;
        for draw in vm_trans{
            let eff=if draw.custom_master!=0
                &&p.custom.get(draw.custom_master).and_then(|a|a.programs.viewmodel_blend()).is_some()
                &&vm_bind.custom.get(&draw.custom_master).and_then(|cb|cb.blend.as_ref()).is_some()
                &&v.custom_viewmodel_refract.contains_key(&draw.custom_master)
            {draw.custom_master}else{0};
            if active_master!=Some(eff){
                if eff==0{
                    let (Some(pipe),Some(bg),Some(refract))=(p.kind(Kind::ViewmodelBlend),&vm_bind.kinds[Kind::ViewmodelBlend as usize],v.viewmodel_refract.as_ref()) else{
                        continue;
                    };
                    pass.set_pipeline(pipe);
                    pass.set_bind_group(0,&bg[i],&[]);
                    pass.set_bind_group(1,refract,&[]);
                }else{
                    let pipe=p.custom.get(eff).unwrap().programs.viewmodel_blend().unwrap();
                    let bg=&vm_bind.custom.get(&eff).unwrap().blend.as_ref().unwrap()[i];
                    let sc=&v.custom_viewmodel_refract[&eff];
                    pass.set_pipeline(pipe);
                    pass.set_bind_group(0,bg,&[]);
                    pass.set_bind_group(1,sc,&[]);
                }
                active_master=Some(eff);
            }
            pass.draw_indexed(draw.indices.clone(),0,draw.instances.clone());
        }
    }
  }
}
#[allow(clippy::too_many_arguments)]
fn encode_native_plugins(
    plugins:&mut [Box<dyn crate::plugin::RenderPluginInstance>],
    stage:crate::plugin::RenderStage,
    e:&mut w::CommandEncoder,
    device:&Device,
    queue:&Queue,
    p:&Programs,
    r:&Persistent,
    depth:&Image,
    motion:&Image,
    color:&Image,
    frame_bind_group:&BindGroup,
    journal:Option<&mut Journal>,
){
    encode_kept_plugins(plugins,stage,e,device,queue,p,r,depth,motion,color,frame_bind_group,journal,None);
}
/// Encode the plugins marked in `kept`, or all of them.
#[allow(clippy::too_many_arguments)]
fn encode_kept_plugins(
    plugins:&mut [Box<dyn crate::plugin::RenderPluginInstance>],
    stage:crate::plugin::RenderStage,
    e:&mut w::CommandEncoder,
    device:&Device,
    queue:&Queue,
    p:&Programs,
    r:&Persistent,
    depth:&Image,
    motion:&Image,
    color:&Image,
    frame_bind_group:&BindGroup,
    mut journal:Option<&mut Journal>,
    kept:Option<&[bool]>,
){
    if plugins.is_empty(){return}
    let ctx=crate::plugin::RenderPassCtx{
        device,
        queue,
        frame_uniform:&r.uniform,
        frame_bind_group,
        hdr_color_view:&color.view,
        hdr_color_texture:&color.texture,
        depth_view:&depth.view,
        depth_texture:&depth.texture,
        motion_view:&motion.view,
        sampler_repeat:&p.tile,
        sampler_clamp:&p.sampler,
        shadow_near_view:Some(&r.shadow[0].view),
        shadow_far_view:Some(&r.shadow[1].view),
        shadow_filter_sampler:Some(&p.shadow_filter),
        lights_buffer:Some(&r.transport.lights),
        light_clusters_buffer:Some(&r.transport.cluster_words),
        box_bvh_buffer:Some(&r.transport.acceleration),
        vertex_delta_buffer:r.world.visuals.as_ref().map(|m|&m.deltas),
        extent:[color.width,color.height],
    };
    for (idx,plugin) in plugins.iter_mut().enumerate(){
        if plugin.stages().contains(&stage)&&kept.is_none_or(|k|k.get(idx)==Some(&true)){
            if let Some(j)=journal.as_deref_mut(){
                j.add(Pass::NativePlugin(idx,stage));
            }
            if let Some(marks)=journal.as_deref_mut().and_then(|j|j.marks.as_mut()){marks.begin(e,crate::gpu_parts::Name::Plugin(plugin.id(),stage.name()));}
            plugin.encode(stage,e,&ctx);
            if let Some(j)=journal.as_deref_mut(){j.end(e);}
        }
    }
}
#[allow(clippy::too_many_arguments)]
pub(super) fn build_viewmodel_frame(
    base:&Frame,
    view:Mat4,
    vm_proj:Mat4,
    vm_px:f32,
    vm_near:f32,
    vm_far:f32,
    jitter:Vec2,
    eye:Vec3,
    reset:bool,
    last_vm_clip:Option<Mat4>,
)->(Frame,Mat4){
    let vm_clip=tr(jitter.x,jitter.y,0.)*vm_proj*view;
    let (vm_inv_clip,vm_camera_dir)=crate::lens::inverse_clip_reverse_z(view,vm_proj,jitter,eye,vm_near,vm_far);
    let mut vf=*base;
    vf.clip=vm_clip;
    vf.previous=if reset{vm_clip}else{last_vm_clip.unwrap_or(vm_clip)};
    vf.inv_clip=vm_inv_clip;
    vf.lens.x=vm_px;
    vf.clip_planes=vec4(vm_near,vm_far,vm_near.recip(),vm_far.recip());
    vf.camera_dir=vm_camera_dir.extend(1.);
    // Mark viewmodel pass (bit 1) and disable separate world skin-diffusion pass (bit 0 = 0).
    vf.shading[1]=crate::lighting::VIEWMODEL_PASS;
    vf.refraction=Vec4::ZERO;
    // Skip world projected decals on held viewmodels while preserving decal[2] relief table offset.
    vf.decal[3]=0;
    // Bend volumes press the world's plants, not what is held.
    vf.bend=[0;4];
    (vf,vm_clip)
}
/// Least share of the newest frame, `frames` after a reset. The first frames
/// get a plain average that covers every jitter phase once. Otherwise the first
/// sample would long outweigh the ones that follow.
fn settling(frames:u32,jitter_phases:u32)->f32{if frames<jitter_phases{1./(frames+1) as f32}else{0.}}
fn halton(n:u32)->Vec2{
    let radical=|base:u32|{
      let mut num=n;let mut v=0.0;let mut denom=1.;
      while num>0{denom*=base as f32;v+=(num%base)as f32/denom;num/=base;}v-0.5
    };
    vec2(radical(2),radical(3))
}
// All readbacks are local, on demand and independent of the game state.
#[cfg(not(target_arch="wasm32"))]
pub(crate) use native::mapped;
#[cfg(feature="portable-ui")]
impl Renderer{
   /// Depth of the last scene draw.
   pub(crate) fn scene_depth(&self)->&w::TextureView{&self.targets.depth.view}
}
#[cfg(target_arch="wasm32")]
pub(crate) async fn mapped(buffer:&Buffer)->JsResult<Vec<u8>>{
    let ready=js_sys::Promise::new(&mut |ok,fail|{
        buffer.map_async(w::MapMode::Read,..,move|result|{
            match result{
                Ok(())=>{let _=ok.call0(&JsValue::UNDEFINED);}
                Err(e)=>{let _=fail.call1(&JsValue::UNDEFINED,&err(e));}
            }
        });
    });
    wasm_bindgen_futures::JsFuture::from(ready).await?;
    let bytes=buffer.slice(..).get_mapped_range().map_err(err)?.to_vec();
    buffer.unmap();
    Ok(bytes)
}
impl Renderer{
    fn staging(&self,len:usize)->Buffer{
        empty(&self.device,"capture staging",w::BufferUsages::COPY_DST|w::BufferUsages::MAP_READ,len)
    }
    async fn copy_buffer(&self,src:&Buffer)->JsResult<Vec<u8>>{
        let len=src.size();
        let output=self.staging(len as usize);
        let mut cmd=self.device.create_command_encoder(&Default::default());
        cmd.copy_buffer_to_buffer(src,0,&output,0,len);
        self.queue.submit([cmd.finish()]);
        mapped(&output).await
    }
    async fn color_region(&self,x:u32,y:u32,width:u32,height:u32)->JsResult<Vec<u8>>{
        self.hdr_region(&self.targets.color,x,y,width,height).await
    }
    async fn hdr_region(&self,img:&Image,x:u32,y:u32,width:u32,height:u32)->JsResult<Vec<u8>>{
        if x>=img.width||y>=img.height||width==0||height==0||width>img.width-x||height>img.height-y{
            return Err(err("invalid capture region"))
        }
        let pitch=(width*8).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
        let output=self.staging((pitch*height)as usize);
        let mut cmd=self.device.create_command_encoder(&Default::default());
        cmd.copy_texture_to_buffer(
            w::TexelCopyTextureInfo{texture:&img.texture,mip_level:0,origin:w::Origin3d{x,y,z:0},aspect:w::TextureAspect::All},
            w::TexelCopyBufferInfo{buffer:&output,layout:w::TexelCopyBufferLayout{offset:0,bytes_per_row:Some(pitch),rows_per_image:None}},
            w::Extent3d{width,height,depth_or_array_layers:1}
        );
        self.queue.submit([cmd.finish()]);
        mapped(&output).await
    }
}
#[wasm_bindgen]
impl Renderer{
    #[wasm_bindgen(js_name = linearPixels)]
    pub async fn linear_pixels(&self,x:u32,y:u32,width:u32,height:u32)->JsResult<Vec<f32>>{
        let data=self.color_region(x,y,width,height).await?;
        Ok(rgb16(&data,width,height))
    }
    /// Actual resolved HDR after anti-aliasing and upscaling, before
    /// display effects or UI. No alternate draw and no camera replacement.
    #[wasm_bindgen(js_name = resolvedPixels)]
    pub async fn resolved_pixels(&self,x:u32,y:u32,width:u32,height:u32)->JsResult<Vec<f32>>{
        if self.frames==0||self.generation==0||self.film.is_some()||self.frame.settings[2]!=0{
            return Err(err("expected a presented game frame"))
        }
        let img=self.shown_image();
        let data=self.hdr_region(img,x,y,width,height).await?;
        Ok(rgb16(&data,width,height))
    }
}
#[cfg(target_arch="wasm32")]
#[wasm_bindgen]
impl Renderer{
    /// The live output mode, as `report().output` gives it.
    #[wasm_bindgen(js_name=outputReport)]
    pub fn output_report(&self)->String{self.output_mode.status(&self.config,self.clock.as_ref()).to_string()}
    /// Copy the next presented frame, UI included, for `presentedPixels`.
    /// Only an extended-range surface can be read.
    #[wasm_bindgen(js_name=capturePresented)]
    pub fn capture_presented(&mut self)->JsResult<()>{
        if !self.config.usage.contains(w::TextureUsages::COPY_SRC){return Err(err("this surface cannot be read back"))}
        self.presented.arm();Ok(())
    }
    /// Encoded RGB of the frame copied after `capturePresented`, three
    /// floats a pixel, top row first: 1 is SDR white.
    #[wasm_bindgen(js_name=presentedPixels)]
    pub async fn presented_pixels(&mut self)->JsResult<Vec<f32>>{
        let (buffer,width,_,pitch,format)=self.presented.take().ok_or_else(||err("no frame was presented since capturePresented"))?;
        let data=mapped(&buffer).await?;
        Ok(crate::output::decode(&data,width,pitch,format))
    }
}
fn rgb16(data:&[u8],width:u32,height:u32)->Vec<f32>{
        let pitch=(width*8).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
        let mut values=Vec::with_capacity((width*height*3)as usize);
        for row in data.chunks_exact(pitch as usize){
            for pixel in row[..(width*8)as usize].chunks_exact(8){
                for pair in pixel[..6].chunks_exact(2){values.push(half::f16::from_le_bytes([pair[0],pair[1]]).to_f32())}
            }
        }
        values
}
#[wasm_bindgen]
impl Renderer{
    #[wasm_bindgen(js_name = objectIds)]
    pub async fn object_ids(&self)->JsResult<Vec<u32>>{
        if self.frame.settings[2]!=4{return Err(err("set debug to 4 for object IDs"))}
        let [width,height,_,_]=self.targets.dimensions();
        let pitch=(width*8).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
        let data=self.color_region(0,0,width,height).await?;
        let mut result=Vec::with_capacity((width*height)as usize);
        for row in data.chunks_exact(pitch as usize){
            for pixel in row[..(width*8)as usize].chunks_exact(8){
                let mut id=0;
                for (i,pair) in pixel[..6].chunks_exact(2).enumerate(){
                    let v=half::f16::from_le_bytes([pair[0],pair[1]]).to_f32();
                    id|=((v*255.).round()as u32)<<(8*i);
                }
                result.push(id)
            }
        }
        Ok(result)
    }
    #[wasm_bindgen(js_name = probeField)]
    pub async fn probe_field(&self)->JsResult<Vec<f32>>{
        if self.frames==0{return Err(err("draw a frame first"))}
        let buf=&self.steady.transport.buffers[0];
        let data=self.copy_buffer(buf).await?;
        Ok(crate::lighting::unpack_probes(&data,self.light_frame.wrapping_sub(1)))
    }
    #[cfg(test)]
    pub(crate) fn test_reconcile_custom_env(
        &mut self,
        flip_forward: bool,
        flip_ray_queries: bool,
        flip_rtt: bool,
        flip_signals_lighting: bool,
    ) -> (u64, u64, f64) {
        let mut env = self.program.env_key();
        if flip_forward {
            env.forward = ForwardFeatures::from_raw_mask(env.forward.raw_mask() ^ 31);
        }
        if flip_ray_queries {
            env.ray_queries = !env.ray_queries;
        }
        if flip_rtt {
            env.rtt = !env.rtt;
        }
        if flip_signals_lighting {
            env.signals.normals = !env.signals.normals;
            env.signals.scatter = !env.signals.scatter;
            env.signals.indirect = !env.signals.indirect;
        }
        let outcome = self
            .program
            .custom
            .reconcile_env(&self.device, self.program.graph.spec.as_ref(), env);
        (outcome.compiled, outcome.cached, outcome.compile_ms)
    }
    #[cfg(test)]
    pub(crate) fn test_noting(&self)->bool{self.noting&&self.targets.notes.is_some()}
    #[cfg(test)]
    pub(crate) fn test_read_custom_gbuf_pixel(&self, x: u32, y: u32) -> ([u32; 4], [u32; 4]) {
        let cg = self.targets.custom_gbuf.as_ref().expect("custom_gbuf allocated");
        let read_tex = |tex: &w::Texture| -> [u32; 4] {
            let pitch = w::COPY_BYTES_PER_ROW_ALIGNMENT;
            let staging = empty(&self.device, "gbuf test read", w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ, pitch as usize);
            let mut enc = self.device.create_command_encoder(&Default::default());
            enc.copy_texture_to_buffer(
                w::TexelCopyTextureInfo { texture: tex, mip_level: 0, origin: w::Origin3d { x, y, z: 0 }, aspect: w::TextureAspect::All },
                w::TexelCopyBufferInfo { buffer: &staging, layout: w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(pitch), rows_per_image: Some(1) } },
                w::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            );
            self.queue.submit([enc.finish()]);
            let bytes = crate::render::native::wait(Some(&self.device), mapped(&staging)).unwrap();
            *bytemuck::from_bytes::<[u32; 4]>(&bytes[..16])
        };
        (read_tex(&cg.gbuf0), read_tex(&cg.gbuf1))
    }
    #[cfg(test)]
    pub(crate) fn test_rtt_slot_custom_gbuf_bytes(&self, slot: usize) -> usize {
        self.rtt_slots
            .get(slot)
            .and_then(|s| s.as_ref())
            .and_then(|s| s.custom_gbuf.as_ref())
            .map_or(0, |cg| cg.bytes)
    }
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn test_read_water_rgba(&self, x: u32, y: u32, width: u32, height: u32) -> Vec<[f32; 4]> {
        let data = crate::render::native::wait(
            Some(&self.device),
            self.hdr_region(&self.targets.water, x, y, width, height),
        )
        .unwrap();
        let pitch = (width * 8).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT) as usize;
        let mut out = Vec::with_capacity((width * height) as usize);
        for row in 0..height as usize {
            let line = &data[row * pitch..row * pitch + width as usize * 8];
            for px in line.chunks_exact(8) {
                let f = |i: usize| half::f16::from_le_bytes([px[i], px[i + 1]]).to_f32();
                out.push([f(0), f(2), f(4), f(6)]);
            }
        }
        out
    }
    #[wasm_bindgen(js_name = gpuVisibility)]
    pub async fn gpu_visibility(&self)->JsResult<String>{
        let data=self.copy_buffer(&self.steady.world.commands).await?;
        let v=data.chunks_exact(4).map(|b|u32::from_le_bytes(b.try_into().unwrap())).collect::<Vec<_>>();
        Ok(json!({"indices":v[0],"visible":v[5],"parents":v[6],"culled":v[7],"children":v[8],
            "occluded":v[9],"requestedMask":v[10],"pendingDiameter":v[11],
            "refinement":self.cluster_summary(0,0).await?}).to_string())
    }
}

