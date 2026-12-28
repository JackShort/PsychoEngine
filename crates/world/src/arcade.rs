//! Interpolated world-space poses for scripted scenes.
use crate::*;
use serde::{Deserialize, Serialize};
use serde_json::{json,Value};
use std::collections::BTreeMap;
#[path="camera_arm.rs"]
mod camera_arm;
pub use camera_arm::CameraArm;
mod actors;
mod bends;
mod cutscene;
pub(crate) use cutscene::check_sequence;
mod decals;
mod flight;
mod haptics;
mod rows;
#[cfg(test)]
mod reply_tests;
mod seats;
pub mod xr;
pub use actors::{Actors,SceneHierarchy};
pub use bends::{BendSample,MAX_BENDS,MAX_SCENE_BENDS,RuntimeBend,RuntimeBends};
pub use cutscene::{Cutscene,MAX_BLEND,MAX_PLACES};
pub use decals::{MAX_DECAL_OPS_PER_TICK,MAX_RUNTIME_DECALS,RuntimeDecal,RuntimeDecals};
pub use seats::{Cuts,SeatView,MAX_VIEWS};
pub use haptics::{Hand,MAX_LOCAL_SEATS,MAX_RUMBLES,MAX_RUMBLE_TICKS};
pub use xr::{ReferenceSpace,XrController,XrHand,XrPose,XrState};
pub use crate::visual::{MaterialOverride,MaterialOverridePatch,MAX_MATERIAL_OVERRIDES_PER_ACTOR};

fn all_sections()->u32{u32::MAX}
fn is_all_sections(v:&u32)->bool{*v==u32::MAX}
fn rtt_default_active()->bool{true}
fn rtt_default_exposure()->f32{1.}
fn rtt_default_every()->u32{1}

#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct RenderTargetState{
    pub eye:[f32;3],
    pub target:[f32;3],
    pub fov:f32,
    #[serde(default)]
    pub roll:f32,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub near_meters:Option<f32>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub far_meters:Option<f32>,
    #[serde(default="rtt_default_active")]
    pub active:bool,
    #[serde(default)]
    pub cut:bool,
    #[serde(default="rtt_default_exposure")]
    pub exposure:f32,
    #[serde(default="rtt_default_every")]
    pub every:u32,
    #[serde(default)]
    pub refresh_serial:u32,
}
impl RenderTargetState{
    pub fn validate(&self)->Result<()>{
        crate::validate_clip_planes(self.near_meters,self.far_meters)?;
        let (eye,target)=(Vec3::from_array(self.eye),Vec3::from_array(self.target));
        if self.eye.iter().chain(&self.target).any(|x|!x.is_finite()||x.abs()>100_000.)
            ||(eye-target).length_squared()<0.0001
            ||!self.fov.is_finite()||!(5.0..=155.).contains(&self.fov)
            ||!self.roll.is_finite()||self.roll.abs()>100.
            ||!self.exposure.is_finite()||!(0.05..=16.).contains(&self.exposure)
            ||self.every>60
        {
            return Err("renderTarget requires distinct eye and target, FOV 5-155, finite roll, exposure 0.05-16 and every 0-60".into());
        }
        Ok(())
    }
    pub fn interpolated(&self,old:&Self,alpha:f32)->Self{
        if self.cut||!self.active||!old.active||alpha>=1.{return self.clone()}
        let blend=|a,b|Vec3::from_array(a).lerp(Vec3::from_array(b),alpha).to_array();
        let lerp=|a:f32,b:f32|a+(b-a)*alpha;
        let clip=|a:Option<f32>,b:Option<f32>,d:f32|match (a,b){(None,None)=>None,_=>Some(lerp(a.unwrap_or(d),b.unwrap_or(d)))};
        let result=Self{
            eye:blend(old.eye,self.eye),
            target:blend(old.target,self.target),
            fov:lerp(old.fov,self.fov),
            roll:lerp(old.roll,self.roll),
            near_meters:clip(old.near_meters,self.near_meters,crate::DEFAULT_NEAR_METERS),
            far_meters:clip(old.far_meters,self.far_meters,crate::DEFAULT_FAR_METERS),
            active:self.active,
            cut:false,
            exposure:lerp(old.exposure,self.exposure),
            every:self.every,
            refresh_serial:self.refresh_serial,
        };
        if result.validate().is_ok(){result}else{self.clone()}
    }
}
#[derive(Debug,Clone,Deserialize,Default,PartialEq)]
#[serde(default,rename_all="camelCase",deny_unknown_fields)]
pub struct RenderTargetChange{
    pub active:Option<bool>,
    pub eye:Option<[f32;3]>,
    pub target:Option<[f32;3]>,
    pub fov:Option<f32>,
    pub roll:Option<f32>,
    pub cut:Option<bool>,
    pub near_meters:Option<f32>,
    pub far_meters:Option<f32>,
    pub exposure:Option<f32>,
    pub every:Option<u32>,
    pub refresh:bool,
}

/// A camera-facing model in the local XY plane. This changes only the drawn pose.
/// The anchor and centre are local Y coordinates. Clearances are in world metres.
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all="camelCase", deny_unknown_fields)]
pub struct Billboard {
    /// Fixed local Y direction in world space, for example along a discharge.
    #[serde(skip_serializing_if="Option::is_none")]
    pub axis: Option<[f32; 3]>,
    pub anchor: f32,
    pub roll: f32,
    pub clearance: f32,
    pub sort_center: f32,
    #[serde(skip_serializing_if="Option::is_none")]
    pub sort_clearance: Option<f32>,
}
impl Billboard {
    fn valid(self) -> bool {
        self.axis.is_none_or(|[x,y,z]| {
            let n=x*x+y*y+z*z;
            n.is_finite() && n > 1e-12 && self.roll == 0.
        }) && self.anchor.abs() <= 100. && self.roll.abs() <= 100. && self.sort_center.abs() <= 100.
            && (0. ..=10000.).contains(&self.clearance)
            && self.sort_clearance.is_none_or(|d| (0. ..=10000.).contains(&d))
    }
}
crate::refill!(Billboard);

/// Hidden actors also return a default pose in every picture. Share its
/// empty material map until an actor gets a per-slot override.
fn empty_overrides()->crate::visual::MaterialOverrides{
    static EMPTY:std::sync::LazyLock<crate::visual::MaterialOverrides>=std::sync::LazyLock::new(Default::default);
    EMPTY.clone()
}

#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct Presentation{
 #[serde(default,skip_serializing_if="Option::is_none")] pub light:Option<Light>,
 #[serde(default,skip_serializing_if="Option::is_none")] pub emitter:Option<illumination::Emission>,
 #[serde(default,skip_serializing_if="Option::is_none")] pub animation:Option<crate::visual::Animation>,
 /// How the shot of a running sequence poses the model, on top of `animation`. Scripts don't see it.
 #[serde(default,skip_serializing_if="Option::is_none")] pub staged:Option<Box<crate::visual::film::Pose>>,
 pub translation:[f32;3],pub rotation:[f32;4],pub scale:[f32;3],pub visible:bool,
 #[serde(default="all_sections",skip_serializing_if="is_all_sections")] pub section_mask:u32,
 pub clip:Option<String>,pub seconds:f32,pub tint:[f32;3],pub emission:f32,pub opacity:f32,
 /// Metres added to the distance by which see-through pieces are sorted, on top of what the `Visual` says.
 #[serde(default,skip_serializing_if="unmoved")] pub sort_offset:f32,
 #[serde(default,skip_serializing_if="Option::is_none")] pub billboard:Option<Billboard>,
 #[serde(default,skip_serializing_if="Option::is_none")] pub roughness:Option<f32>,
 #[serde(default,skip_serializing_if="Option::is_none")] pub metallic:Option<f32>,
 #[serde(default,skip_serializing_if="Option::is_none")] pub wetness:Option<f32>,
 #[serde(default,skip_serializing_if="Option::is_none")] pub wetness_direct:Option<bool>,
 #[serde(default,skip_serializing_if="Option::is_none")] pub layer_blend:Option<f32>,
 #[serde(default,skip_serializing_if="Option::is_none")] pub layer_blend_offset:Option<f32>,
 /// Shared with the tick before and with what is drawn until it changes.
 #[serde(default="empty_overrides",skip_serializing_if="crate::visual::no_overrides")] pub materials:crate::visual::MaterialOverrides,
 /// Set only in what [`State::presentation`] returns, for a model that has broken.
 #[serde(skip)] pub pieces:Option<crate::visual::Pieces>,
}
crate::refill!(Presentation{light,emitter,animation,staged,translation,rotation,scale,visible,section_mask,clip,seconds,tint,emission,opacity,sort_offset,billboard,
 roughness,metallic,wetness,wetness_direct,layer_blend,layer_blend_offset,materials,pieces});
crate::refill!(crate::visual::Animation,Box<crate::visual::film::Pose>,crate::visual::Pieces);
impl Default for Presentation{
 fn default()->Self{Self{light:None,emitter:None,animation:None,staged:None,translation:[0.;3],rotation:[0.,0.,0.,1.],scale:[1.;3],visible:true,section_mask:u32::MAX,clip:None,seconds:0.,tint:[1.;3],emission:1.,opacity:1.,sort_offset:0.,billboard:None,roughness:None,metallic:None,wetness:None,wetness_direct:None,layer_blend:None,layer_blend_offset:None,materials:empty_overrides(),pieces:None}}
}
/// What the actors show in one picture. Whoever asks for them in the order of
/// their ids, which most do, finds each with one comparison instead of a search.
pub struct Shown<'a>{
    frame:Option<&'a Arcade>,
    alpha:f32,
    rows:Vec<ShownRow<'a>>,
    /// The row after the one that was found last. Threads may disturb each other here, which costs them a search.
    next:std::sync::atomic::AtomicUsize,
}
struct ShownRow<'a>{
    id:&'a str,
    current:&'a Presentation,
    previous:&'a Presentation,
    enabled:bool,
}
impl Shown<'_>{
 fn find(&self,id:&str,from:usize)->Option<usize>{
    use std::cmp::Ordering::*;
    let mut end=self.rows.len();
    let mut start=if from==end{0}else{from};
    // Compare a nearby id just once. A jump back or ahead only needs
    // a search of the part of the table that could still hold it.
    for row in self.rows[start..].iter().take(8){
        match row.id.cmp(id){
            Equal=>return Some(start),
            Less=>start+=1,
            Greater if start==from=>{end=start;start=0;break}
            Greater=>return None,
        }
    }
    self.rows[start..end].binary_search_by(|r|r.id.cmp(id)).ok().map(|i|start+i)
 }
 /// An actor that was already hidden often stays hidden. Its last
 /// placement still matters, but there is no reason to build a whole pose.
 /// Disabled physics bodies still need sampling for their interpolated pose.
 pub fn hidden(&self,id:&str)->Option<&Presentation>{
    let mut hint=usize::MAX;self.hidden_at(id,&mut hint)
 }
 /// An index in last frame's rows is only a hint. A new actor, a removed
 /// actor or even a different world cannot make it refer to a stale pose.
 #[inline]
 fn locate(&self,id:&str,hint:&mut usize)->Option<usize>{
    if self.rows.get(*hint).is_some_and(|r|r.id==id){return Some(*hint)}
    *hint=self.find(id,self.next.load(std::sync::atomic::Ordering::Relaxed))?;
    Some(*hint)
 }
 pub fn hidden_at(&self,id:&str,hint:&mut usize)->Option<&Presentation>{
    use std::sync::atomic::Ordering::Relaxed;
    let at=self.locate(id,hint)?;
    let p=self.rows[at].current;
    if p.visible{return None}
    self.next.store(at+1,Relaxed);
    Some(p)
 }
 pub fn get(&self,id:&str)->Option<Presentation>{
    let mut hint=usize::MAX;self.get_at(id,&mut hint)
 }
 /// Update the caller's per-controller hint after a successful lookup.
 pub fn get_at(&self,id:&str,hint:&mut usize)->Option<Presentation>{
    use std::sync::atomic::Ordering::Relaxed;
    let at=self.locate(id,hint)?;
    self.next.store(at+1,Relaxed);
    let ShownRow{id,current,previous,enabled}=self.rows[at];
    // Many games keep more actors ready than they show. There is nothing to tell of those but their place.
    if !current.visible{
        let (translation,rotation,scale)=(current.translation,current.rotation,current.scale);
        return Some(Presentation{translation,rotation,scale,visible:false,..Default::default()})
    }
    let root=current.sample_root(previous,self.alpha,enabled);
    Some(self.frame?.with_pieces(id,root,self.alpha))
 }
}
impl Presentation{
 fn sample_root(&self,previous:&Self,alpha:f32,enabled:bool)->Self{
    let mut pose=self.sample(previous,alpha);
    pose.visible&=enabled;
    pose.pieces=None;
    pose
 }
}
impl Arcade{
 fn with_pieces(&self,id:&str,mut pose:Presentation,alpha:f32)->Presentation{
    pose.pieces=self.native_states.pieces(id,alpha);
    pose
 }
}
impl State {
 pub fn presentation(&self,id:&str,alpha:f32)->Option<Presentation>{
    let alpha=alpha.clamp(0.,1.);
    let root=self.root_presentation(id,alpha)?;
    Some(self.play.as_ref()?.with_pieces(id,root,alpha))
 }
 /// Sample the actor without asking its plugin to interpolate each fragment.
 /// Attached lights and decals need only this pose. Use [Self::presentation]
 /// to draw the model itself.
 pub fn root_presentation(&self,id:&str,alpha:f32)->Option<Presentation>{
    let frame=self.play.as_ref()?;
    let current=frame.poses.get(id)?;
    let enabled=frame.physics.pose(id).is_none_or(|b|b.enabled);
    Some(current.sample_root(frame.previous.get(id).unwrap_or(current),alpha.clamp(0.,1.),enabled))
 }
 /// The same for all actors of a picture. See [`Shown`].
 pub fn shown(&self,alpha:f32)->Shown<'_>{
    let alpha=alpha.clamp(0.,1.);
    let frame=self.play.as_ref();
    let mut rows=Vec::with_capacity(frame.map_or(0,|f|f.poses.len()));
    if let Some(f)=frame{
        let mut previous=f.previous.along("");
        let current_only=alpha>=1.||f.previous.shares(&f.poses);
        // Poses and bodies have the same order. Walk the disabled bodies
        // once, avoiding a separate physics search for every visible actor.
        let mut disabled=f.physics.poses().filter_map(|(id,p)|(!p.enabled).then_some(id)).peekable();
        rows.extend(f.poses.iter().map(|(id,current)|{
            let id=id.as_str();
            let old=if current_only||!current.visible{current}else{previous(id).unwrap_or(current)};
            let enabled=!current.visible||{
                while disabled.next_if(|&key|key<id).is_some(){}
                disabled.peek()!=Some(&id)
            };
            ShownRow{id,current,previous:old,enabled}
        }));
    }
    Shown{frame,alpha,rows,next:Default::default()}
 }
 /// Whether a simulation shows the pieces of this entity's model instead of the whole. See [`crate::visual::Form`].
 pub fn broken(&self,id:&str)->bool{
    self.play.as_ref().is_some_and(|f|f.native_states.broken(id))
 }
 pub fn material_param(&self,id:&str,default:[f32;4],alpha:f32)->[f32;4]{
    self.play.as_ref().map_or(default,|g|g.material_param(id,default,alpha))
 }
 pub fn pass_param(&self,id:&str,default:[f32;4],alpha:f32)->[f32;4]{
    self.play.as_ref().map_or(default,|g|g.pass_param(id,default,alpha))
 }
 pub fn named_material_params(&self,id:&str,master:&crate::materials::MaterialAsset,base_values:&BTreeMap<String,crate::materials::ParamValue>,alpha:f32)->BTreeMap<String,crate::materials::ParamValue>{
    match self.play.as_ref(){
        Some(g)=>g.named_material_params(id,master,base_values,alpha),
        None=>master.params.iter().map(|(k,spec)|{
            let mut v=base_values.get(k).unwrap_or(&spec.default).clone();
            v.canonicalize();
            (k.clone(),v)
        }).collect(),
    }
 }
}
use glam::{Quat,Vec3};
use physics::{PhysicsQuery,ContactPhase};

#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Default)]
#[serde(rename_all="camelCase",deny_unknown_fields,default)]
pub struct Driver{
    /// Per-actor data sent to the game, e.g. patrol speed or a pool index.
    pub data:Value,
    pub hidden:bool,
    pub receive:Option<bool>,
    #[serde(skip_serializing_if="Option::is_none")]pub pool:Option<String>,
    #[serde(skip_serializing_if="BTreeMap::is_empty")]pub components:BTreeMap<String,Value>,
    #[serde(skip_serializing_if="BTreeMap::is_empty")]pub bindings:BTreeMap<String,crate::sdk::Binding>,
    #[serde(default,skip_serializing_if="Option::is_none")]pub visibility:Option<crate::network_view::Visibility>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub component_visibility:BTreeMap<String,crate::network_view::Visibility>,
}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Default)]
#[serde(rename_all="camelCase",deny_unknown_fields,default)]
pub struct Play{
    #[serde(skip_serializing_if="Option::is_none")]pub navigation:Option<crate::navigation::walk::Config>,
    #[serde(skip_serializing_if="Option::is_none")]pub levels:Option<crate::levels::Config>,
    #[serde(skip_serializing_if="Option::is_none")]pub npc:Option<crate::npc::Config>,
    #[serde(skip_serializing_if="Option::is_none")]pub sdk:Option<crate::sdk::Config>,
    /// The fields of actors that a world script without the SDK gets. All of them if absent.
    #[serde(skip_serializing_if="Option::is_none")]pub actor_view:Option<crate::sdk::ActorView>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub params:BTreeMap<String,crate::params::ParamSpec>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub triggers:BTreeMap<String,crate::params::TriggerSpec>,
    pub state:Value,
    pub ui:Value,pub controls:Value,pub audio:Value,
    /// Authored animation graphs that an actor binds with `animation.graph`.
    #[serde(skip_serializing_if="crate::visual::graph::Library::is_empty")]pub animation:crate::visual::graph::Library,
    pub physics:PhysicsConfig,
    #[serde(default,skip_serializing_if="Option::is_none")]pub network:Option<crate::network_view::NetworkConfig>,
    /// Sequences that the game can start by name. See [`crate::cutscene`].
    #[serde(skip_serializing_if="BTreeMap::is_empty")]pub sequences:BTreeMap<String,Value>,
    /// Runtime-only projection from the checked cell directory.
    #[serde(skip)] pub cell_solids:crate::levels::window::Solids,
}
impl Play {
    pub fn validate(&self)->Result<()>{
        self.validate_with_budgets(&crate::ResolvedBudgets::default())
    }
    pub fn validate_with_budgets(&self,budgets:&crate::ResolvedBudgets)->Result<()>{
        self.physics.validate()?;
        if let Some(cfg)=&self.navigation{cfg.validate()?}
        crate::audio::validate_play(self)?;
        crate::audio::EventBank::compile(&self.audio)?;
        self.animation.validate()?;
        if let Some(npc)=&self.npc{npc.validate()?}
        if let Some(net)=&self.network{net.validate()?}
        if let Some(view)=&self.actor_view{
            if self.sdk.is_some(){return Err("play.actorView is for a script without the SDK. Set play.sdk.actorView instead".into())}
            view.validate_plain()?
        }
        crate::params::validate_specs(&self.params,&self.triggers)?;
        let unconstrained=budgets.simulation.is_unconstrained();
        if !self.state.is_null(){crate::state_size::check_for_budgets("play.state",&self.state,32,budgets)?}
        for (k,v) in [("ui",&self.ui),("controls",&self.controls)]{
            if !v.is_null(){
                if !v.is_object(){return Err(format!("play.{k} must be an object"))}
                if !unconstrained{
                    let kib=32usize.saturating_mul(budgets.simulation.vm_scale() as usize);
                    if v.to_string().len()>kib.saturating_mul(1024){return Err(format!("play.{k} must be an object up to {kib} KiB"))}
                }
            }
        }
        if !self.audio.is_null(){crate::state_size::check_audio_for_budgets(&self.audio,budgets)?}
        Ok(())
    }
}
pub(crate) fn compose_world_pose(parent:&Presentation,local:&Transform)->([f32;3],[f32;4],[f32;3]){
    let pt=Vec3::from_array(parent.translation);
    let pq=Quat::from_array(parent.rotation).normalize();
    let ps=Vec3::from_array(parent.scale);
    let lt=Vec3::from_array(local.translation);
    let lq=Quat::from_array(local.rotation).normalize();
    let ls=Vec3::from_array(local.scale);
    let wt=pt+pq*(ps*lt);
    let wq=(pq*lq).normalize();
    let ws=ps*ls;
    (wt.to_array(),wq.to_array(),ws.to_array())
}
pub(crate) fn world_to_local_transform(parent:&Presentation,wt:[f32;3],wq:[f32;4],ws:[f32;3])->Transform{
    let pt=Vec3::from_array(parent.translation);
    let pq=Quat::from_array(parent.rotation).normalize();
    let inv_q=pq.inverse();
    let ps=Vec3::from_array(parent.scale);
    let inv_s=Vec3::new(
        if ps.x.abs()>1e-6{1./ps.x}else{1.},
        if ps.y.abs()>1e-6{1./ps.y}else{1.},
        if ps.z.abs()>1e-6{1./ps.z}else{1.},
    );
    let lt=(inv_q*(Vec3::from_array(wt)-pt))*inv_s;
    let lq=(inv_q*Quat::from_array(wq).normalize()).normalize();
    let ls=Vec3::from_array(ws)*inv_s;
    Transform{translation:lt.to_array(),rotation:lq.to_array(),scale:ls.to_array()}
}
pub(crate) fn scene_graph_actor_ids(p:&Project)->std::collections::BTreeSet<String>{
    Cast::new(p.uses_scene_graph(),&p.scene.entities).sorted.into_iter().map(|(id,_)|id.to_string()).collect()
}
/// The entities of a scene that are actors. In a scene graph that also goes for all that have a
/// parent or a child.
pub(crate) struct Cast<'a>{
    entities:&'a [Entity],
    /// In the order of the scene.
    pub actors:Vec<&'a Entity>,
    /// By ID.
    pub sorted:Vec<(&'a str,&'a Entity)>,
    /// Where each of `actors` is in `sorted`.
    places:Vec<u32>,
    all:std::cell::OnceCell<std::collections::HashMap<&'a str,&'a Entity>>,
}
impl<'a> Cast<'a>{
    pub fn new(sg:bool,entities:&'a [Entity])->Self{
        let mut above=vec![];
        if sg{above.extend(entities.iter().filter_map(|e|e.parent.as_deref()));above.sort_unstable();above.dedup();}
        let actors:Vec<_>=entities.iter().filter(|e|{
            let c=&e.components;
            c.driver.is_some()||c.body.is_some()||!c.plugin_data.is_empty()
                ||(sg&&(e.parent.is_some()||above.binary_search(&e.id.as_str()).is_ok()))
        }).collect();
        let mut by_id:Vec<_>=actors.iter().zip(0u32..).map(|(&e,i)|(e.id.as_str(),e,i)).collect();
        by_id.sort_by_key(|v|v.0);
        let mut places=vec![0;actors.len()];
        for (place,v) in by_id.iter().enumerate(){places[v.2 as usize]=place as u32}
        Self{entities,sorted:by_id.into_iter().map(|(id,e,_)|(id,e)).collect(),actors,places,all:Default::default()}
    }
    /// Whether an actor has this ID.
    pub fn has(&self,id:&str)->bool{self.place(id).is_some()}
    fn place(&self,id:&str)->Option<usize>{self.sorted.binary_search_by(|v|v.0.cmp(id)).ok()}
    /// Any entity of the scene. Unlike `Project::by_id` it also misses fast, as links to actors in
    /// cells that aren't live do.
    pub fn find(&self,id:&str)->Option<&'a Entity>{
        self.all.get_or_init(||self.entities.iter().map(|e|(e.id.as_str(),e)).collect()).get(id).copied()
    }
}

/// An emitter with a `simulation`. Those in local space are listed only under an actor.
#[derive(Clone,Debug)]
pub struct EmitterSpec{
    pub id:String,
    pub mount_actor:Option<String>,
    pub direct:bool,
    pub local:glam::Mat4,
    pub static_pos:[f32;3],
    pub static_rot:[f32;4],
    pub base_rate:f32,
    pub base_linear_color:[f32;3],
    pub config:crate::particles::Config,
}
pub(crate) fn hex_to_linear(s:&str)->[f32;3]{
    let hex=u32::from_str_radix(s.trim_start_matches('#'),16).unwrap_or(0xffffff);
    let c=|shift:u32|{let v=((hex>>shift)&0xff) as f32/255.;v*v};
    [c(16),c(8),c(0)]
}
fn decompose_pos_rot(m:glam::Mat4)->([f32;3],[f32;4]){
    let pos=m.w_axis.truncate();
    let x=m.x_axis.truncate().normalize_or(Vec3::X);
    let y=m.y_axis.truncate().normalize_or(Vec3::Y);
    let z=m.z_axis.truncate().normalize_or(Vec3::Z);
    let rot=Quat::from_mat3(&glam::Mat3::from_cols(x,y,z));
    let rot=if rot.is_finite()&&rot.length_squared()>1e-8{rot.normalize()}else{Quat::IDENTITY};
    (pos.to_array(),rot.to_array())
}
/// The poses of an emitter's actor now and a tick ago, and whether that is there.
type Mount<'a>=(Option<&'a Presentation>,Option<&'a Presentation>,bool);
/// Finds that for emitters in the order of their actors. Several can stand on the same one.
struct Mounts<'a,F>{
    poses:crate::shared::Along<'a,Presentation>,before:F,
    members:Option<crate::shared::Along<'a,crate::sdk::Member>>,last:Option<(&'a str,Mount<'a>)>,
}
impl<'a,F:FnMut(&str)->Option<&'a Presentation>> Mounts<'a,F>{
    fn of(&mut self,spec:&'a EmitterSpec)->Mount<'a>{
        let Some(id)=spec.mount_actor.as_deref() else{return (None,None,true)};
        match self.last{
            Some((last,mount)) if last==id=>mount,
            _=>{
                let pose=self.poses.get(id);
                let listed=self.members.as_mut().is_none_or(|m|m.get(id).is_some());
                let mount=(pose,(self.before)(id),listed&&pose.is_some());
                self.last=Some((id,mount));
                mount
            }
        }
    }
}
/// What an emitter does in one tick.
#[derive(Clone,Copy)]
struct Emitted{pos:[f32;3],rot:[f32;4],prev_pos:[f32;3],prev_rot:[f32;4],rate:f32,scale:crate::particles::Scale,color:[f32;3],opacity:f32,visible:bool}
impl Emitted{
    fn of<'p>(spec:&EmitterSpec,(pose,prev,member):Mount<'p>,enabled:impl FnOnce(&str)->bool,
        trail:&crate::particles::EmitterTrail,last_color:&mut Option<(&'p str,[f32;3])>)->Self{
        use crate::particles::Scale;
        let Some(actor)=&spec.mount_actor else{
            return Self{pos:spec.static_pos,rot:spec.static_rot,prev_pos:spec.static_pos,prev_rot:spec.static_rot,rate:spec.base_rate,scale:Scale::default(),
                color:spec.base_linear_color,opacity:spec.config.opacity,visible:true}
        };
        let Some(pose)=pose.filter(|_|member) else{
            let (pos,rot)=trail.samples.last().map_or((spec.static_pos,spec.static_rot),|s|(s.position,s.rotation));
            return Self{pos,rot,prev_pos:pos,prev_rot:rot,rate:0.,scale:Scale::default(),color:spec.base_linear_color,opacity:spec.config.opacity,visible:false}
        };
        let prev=prev.unwrap_or(pose);
        let ((pos,rot),(prev_pos,prev_rot))=if spec.direct{
            ((pose.translation,pose.rotation),(prev.translation,prev.rotation))
        }else{
            let place=|p:&Presentation|decompose_pos_rot(glam::Mat4::from_scale_rotation_translation(
                Vec3::from_array(p.scale),
                Quat::from_array(p.rotation).normalize(),
                Vec3::from_array(p.translation),
            )*spec.local);
            (place(pose),place(prev))
        };
        let (rate,scale,base)=match &pose.emitter{
            Some(em) if spec.direct=>{
                // Pool neighbours usually share a pigment. Compare the current
                // setting, not its authored default or last tick's appearance.
                let base=match *last_color{
                    Some((key,color)) if key==em.color.as_str()=>color,
                    _=>{
                        let color=hex_to_linear(&em.color);
                        *last_color=Some((em.color.as_str(),color));
                        color
                    }
                };
                (em.rate,Scale{size:em.size,speed:em.speed},base)
            },
            _=>(spec.base_rate,Scale::default(),spec.base_linear_color),
        };
        let color=std::array::from_fn(|i|base[i]*pose.tint[i]*pose.emission);
        let opacity=(spec.config.opacity*pose.opacity).clamp(0.,1.);
        Self{pos,rot,prev_pos,prev_rot,rate,scale,color,opacity,visible:pose.visible&&enabled(actor)}
    }
    fn record(&self,trail:&mut crate::particles::EmitterTrail,tick:u32,visible:bool,config:&crate::particles::Config){
        trail.record(tick,self.pos,self.rot,self.prev_pos,self.prev_rot,self.rate,self.scale,self.color,self.opacity,visible,config)
    }
}
impl EmitterSpec{
    // Stages keep the unmounted sites first, then all mounts in actor order.
    // Interleave the two sorted runs when pairing with the trail map. A pool
    // of direct actors and a few static fires then need no secondary index.
    // Never reorder mounts relative to one another. Child IDs may still be
    // out of sequence and use the same indexed fallback as restored maps.
    pub(crate) fn recording_order(specs:&[Self])->impl Iterator<Item=&Self>{
        let (fixed,mounted)=specs.split_at(specs.partition_point(|s|s.mount_actor.is_none()));
        let (mut a,mut b)=(fixed.iter().peekable(),mounted.iter().peekable());
        std::iter::from_fn(move||match (a.peek(),b.peek()){
            (Some(l),Some(r)) if l.id<=r.id=>a.next(),
            (_,Some(_))=>b.next(),
            _=>a.next(),
        })
    }
    pub(crate) fn list(terrain:&Terrain,cast:&Cast)->Vec<Self>{
        let entities=cast.entities;
        let simulated=|e:&Entity|e.components.emitter.as_ref().is_some_and(|em|em.simulation.is_some());
        if !entities.iter().any(simulated){return vec![]}
        fn local_mat(terrain: &Terrain, e: &Entity) -> glam::Mat4 {
            let t = &e.components.transform;
            let mut pos = Vec3::from_array(t.translation);
            if e.parent.is_none() {
                pos.y += terrain.height(pos.x, pos.z);
            }
            let q = Quat::from_array(t.rotation);
            let q = if q.is_finite() && q.length_squared() > 1e-8 { q.normalize() } else { Quat::IDENTITY };
            glam::Mat4::from_scale_rotation_translation(Vec3::from_array(t.scale), q, pos)
        }
        fn world_mat(terrain: &Terrain, cast: &Cast, e: &Entity) -> glam::Mat4 {
            // No way up is longer than the scene, unless it is a loop.
            let parent = |e: &&Entity| e.parent.as_deref().and_then(|id| cast.find(id));
            let chain: Vec<_> = std::iter::successors(Some(e), parent)
                .take(cast.entities.len() + 1)
                .map(|e| local_mat(terrain, e))
                .collect();
            chain.into_iter().rev().reduce(|a, b| a * b).unwrap()
        }
        let mut list:Vec<Self>=entities.iter().filter_map(|e|{
            let emitter=e.components.emitter.as_ref()?;
            let config=emitter.simulation.as_ref()?;
            let world_m=world_mat(terrain, cast, e);
            let (static_pos,static_rot)=decompose_pos_rot(world_m);
            let (mount_actor,direct,local)=if cast.has(&e.id){
                (Some(e.id.clone()),true,glam::Mat4::IDENTITY)
            }else{
                let mut cur=e.parent.as_deref();
                let mut found=None;
                for _ in 0..cast.entities.len(){
                    let Some(pid)=cur else{break};
                    let Some(anc)=cast.find(pid) else{break};
                    if cast.has(&anc.id){
                        let local=world_mat(terrain, cast, anc).inverse()*world_m;
                        found=Some((Some(anc.id.clone()),false,local));
                        break;
                    }
                    cur=anc.parent.as_deref();
                }
                found.unwrap_or((None,false,glam::Mat4::IDENTITY))
            };
            // Without an actor, a local emitter keeps its authored rate.
            if config.space==crate::particles::Space::Local&&mount_actor.is_none(){return None}
            Some(Self{
                id:e.id.clone(),
                mount_actor,
                direct,
                local,
                static_pos,
                static_rot,
                base_rate:emitter.rate,
                base_linear_color:hex_to_linear(&emitter.color),
                config:config.clone(),
            })
        }).collect();
        // In the order of their actors, so that a tick can walk along the tables of those.
        list.sort_by(|a,b|(&a.mount_actor,&a.id).cmp(&(&b.mount_actor,&b.id)));
        list
    }
}

#[derive(Clone,Debug)]
pub struct Stage{
    pub walk:Result<Option<std::sync::Arc<crate::navigation::walk::Mesh>>>,
    pub level:Option<crate::levels::Context>,
    pub native_plugins:std::sync::Arc<crate::plugin::PluginRegistry>,
    pub audio:crate::Lent<crate::audio::Sources>,
    pub sound_bank:crate::Lent<Result<crate::audio::EventBank>>,
    pub npc:Option<crate::npc::Plan>,
    pub weather:crate::climate::Weather,
    /// Of a camera that names none.
    pub grade:crate::grading::Grade,
    pub atmosphere:crate::climate::Atmosphere,
    pub day_cycle:f32,
    pub plan:Option<crate::sdk::Plan>,
    /// What a world script without the SDK sees of its actors.
    pub actor_view:Option<crate::sdk::ActorView>,
    pub hierarchy:SceneHierarchy,
    pub timelines:crate::visual::Timelines,
    pub param_specs:crate::Lent<BTreeMap<String,crate::params::ParamSpec>>,
    pub trigger_specs:crate::Lent<BTreeMap<String,crate::params::TriggerSpec>>,
    pub sequences:crate::cutscene::Programs,
    /// How far the origin of a streamed world has moved since the level opened. Fog volumes and the
    /// heights of haze keep the frame that it opened in, `water_y` follows.
    pub frame_shift:[f32;3],
    pub terrain:Terrain,pub water_y:f32,pub actors:Actors,
    pub world_id:String,
    pub budgets:crate::ResolvedBudgets,
    pub emitters:Vec<EmitterSpec>,
    pub has_gpu:bool,
    pub gpu_materials:std::collections::BTreeSet<String>,
    pub gpu_passes:std::collections::BTreeSet<String>,
    pub material_param_specs:crate::Lent<BTreeMap<String,BTreeMap<String,crate::materials::ParamSpec>>>,
    pub material_surface_assets:crate::Lent<std::collections::BTreeSet<String>>,
    /// Evaluable models of the actors linked to physics ragdolls.
    pub(crate) ragdoll_models:Result<crate::physics::animated::Models>,
    /// Evaluable bound models for animated hit regions and bone/socket queries.
    pub(crate) animated_models:Result<crate::physics::animated::Catalog>,
}
impl Stage{
    pub fn from_project(p:&Project)->Self{
        Self::from_project_with_plugins(p,std::sync::Arc::new(crate::plugin::global_sim_registry()))
    }
    pub fn from_project_with_plugins(p:&Project,native_plugins:std::sync::Arc<crate::plugin::PluginRegistry>)->Self{
        let cast=Cast::new(p.uses_scene_graph(),&p.scene.entities);
        let actors=Actors::new(&cast,&Actors::default());
        let emitters=EmitterSpec::list(p.game.terrain(),&cast);
        let hierarchy=SceneHierarchy::new(p.uses_scene_graph(),&cast,&actors);
        let plan=p.game.play.as_ref().and_then(|v|v.sdk.clone()).map(|config|crate::sdk::Plan::new(p,config.into(),&hierarchy,&cast));
        let sound_bank=p.game.play.as_ref().map_or_else(||Ok(Default::default()),|v|crate::audio::EventBank::compile(&v.audio));
        let (param_specs,trigger_specs)=p.game.play.as_ref().map_or_else(Default::default,|h|(h.params.clone(),h.triggers.clone()));
        let has_gpu=p.game.gpu.is_some();
        let gpu_materials=p.game.gpu.as_ref().map(|g|g.materials.iter().map(|m|m.id.clone()).collect()).unwrap_or_default();
        let gpu_passes=p.game.gpu.as_ref().map(|g|g.passes.iter().map(|p|p.id.clone()).collect()).unwrap_or_default();
        let mut material_param_specs=BTreeMap::new();
        for (id,mat) in &p.materials{
            material_param_specs.insert(id.clone(),mat.params.clone());
        }
        for (id,inst) in &p.material_instances{
            if let Some(parent)=p.materials.get(&inst.parent){
                material_param_specs.insert(id.clone(),parent.params.clone());
            }
        }
        let material_surface_assets=p.assets.iter().filter(|(_,a)|a.format=="surface").map(|(id,_)|id.clone()).collect::<std::collections::BTreeSet<_>>();
        let mut bound=Default::default();
        Self{sound_bank:sound_bank.into(),sequences:crate::cutscene::programs(p),audio:crate::audio::Sources::new(p).into(),level:None,walk:crate::navigation::walk::Mesh::from_project_with_plugins(p,&native_plugins),native_plugins,weather:(&p.game.environment).into(),grade:p.game.environment.grade.unwrap_or_default(),day_cycle:p.game.environment.day_cycle,atmosphere:p.game.environment.atmosphere.clone().unwrap_or_default(),plan,actor_view:p.game.play.as_ref().and_then(|v|v.actor_view.clone()),hierarchy,npc:crate::npc::Plan::from_project(p),timelines:crate::visual::Timelines::new(p),param_specs:param_specs.into(),trigger_specs:trigger_specs.into(),terrain:p.game.terrain().clone(),frame_shift:[0.;3],water_y:p.game.environment.water_y,actors,world_id:p.game.id.clone(),budgets:p.budgets(),emitters,has_gpu,gpu_materials,gpu_passes,material_param_specs:material_param_specs.into(),material_surface_assets:material_surface_assets.into(),ragdoll_models:crate::physics::animated::prepare(p,p,&cast,&mut bound),animated_models:crate::physics::animated::Catalog::prepare(p,p,&cast,bound)}
    }
    /// The stage of a streamed world after its live cells changed, before the origin moves. `frame`
    /// has the game and the scene of now, `source` the assets that both name. All that doesn't
    /// depend on the scene or was read of an asset is shared with this stage, and the rest equals
    /// that of `from_project`.
    pub(crate) fn follow_stream(
        &self,
        source: &Project,
        frame: &Project,
        walk: Result<Option<std::sync::Arc<crate::navigation::walk::Mesh>>>,
    ) -> Self {
        let entities = &frame.scene.entities;
        let terrain = frame.game.terrain();
        let sg = frame.uses_scene_graph();
        let cast = Cast::new(sg, entities);
        let actors = Actors::new(&cast, &self.actors);
        let hierarchy = SceneHierarchy::new(sg, &cast, &actors);
        let mut bound = self.animated_models.as_ref().map(|c| c.assets()).unwrap_or_default();
        Self {
            actors,
            emitters: EmitterSpec::list(terrain, &cast),
            plan: self.plan.as_ref().map(|p| crate::sdk::Plan::new(frame, p.config.clone(), &hierarchy, &cast)),
            hierarchy,
            npc: crate::npc::Plan::from_project(frame),
            timelines: self.timelines.follow(source, entities),
            ragdoll_models: crate::physics::animated::prepare(source, frame, &cast, &mut bound),
            animated_models: crate::physics::animated::Catalog::prepare(source, frame, &cast, bound),
            terrain: terrain.clone(),
            walk,
            level: None,
            frame_shift: [0.; 3],
            water_y: frame.game.environment.water_y,
            native_plugins: self.native_plugins.clone(),
            audio: self.audio.clone(),
            sound_bank: self.sound_bank.clone(),
            weather: self.weather.clone(),
            grade: self.grade,
            atmosphere: self.atmosphere.clone(),
            day_cycle: self.day_cycle,
            actor_view: self.actor_view.clone(),
            param_specs: self.param_specs.clone(),
            trigger_specs: self.trigger_specs.clone(),
            sequences: self.sequences.clone(),
            world_id: self.world_id.clone(),
            budgets: self.budgets.clone(),
            has_gpu: self.has_gpu,
            gpu_materials: self.gpu_materials.clone(),
            gpu_passes: self.gpu_passes.clone(),
            material_param_specs: self.material_param_specs.clone(),
            material_surface_assets: self.material_surface_assets.clone(),
        }
    }
}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct Lens{
    pub eye:[f32;3],pub target:[f32;3],pub fov:f32,
    #[serde(default)] pub roll:f32,
    /// What is up in the picture before `roll` turns it. Without it that is +Y, or -Z straight up and down.
    #[serde(default,skip_serializing_if="Option::is_none")] pub up:Option<[f32;3]>,
    #[serde(default)] pub cut:bool,
    #[serde(default)] pub focus:f32,
    /// Optional receiver point for diffuse probe grids in current world coordinates.
    /// Moving it must not turn the view or move its shadow maps.
    #[serde(default,skip_serializing_if="Option::is_none")] pub probe_target:Option<[f32;3]>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub near_meters:Option<f32>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub far_meters:Option<f32>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub viewmodel_fov:Option<f32>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub viewmodel_near_meters:Option<f32>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub viewmodel:Option<bool>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub grade:Option<crate::grading::Grade>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub optics:Option<crate::grading::Optics>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub arm:Option<Box<CameraArm>>,
    /// What the lights of a shot do to the picture.
    #[serde(default,skip_serializing_if="Vec::is_empty")] pub film_lights:Vec<crate::sequence::lights::Cue>,
    /// How loud a shot makes the mix that the game and the player set.
    #[serde(default,skip_serializing_if="Option::is_none")] pub gains:Option<crate::audio::Gains>,
}
impl Lens{
    pub fn validate_probe_target(point:Option<[f32;3]>)->Result<()>{
        if point.is_some_and(|v|v.iter().any(|n|!n.is_finite()||n.abs()>100_000.)){
            return Err("camera.probeTarget needs finite world coordinates within 100000 m".into())
        }
        Ok(())
    }
    pub fn validate(&self)->Result<()>{
        Self::validate_probe_target(self.probe_target)?;
        if let Some(arm)=self.arm.as_deref(){
            arm.validate()?;
            if Vec3::from_array(self.eye).distance(Vec3::from_array(self.target))>10_000.{
                return Err("camera.arm requires an eye within 10000 m of its target".into())
            }
        }
        if let Some(g)=self.grade{g.validate()?}
        if let Some(o)=self.optics{o.compile(self.fov,1.)?;}
        if self.gains.is_some_and(|g|!g.valid()){return Err("camera gains must be 0 to 4".into())}
        if self.up.is_some_and(|v|!v.iter().all(|x|x.abs()<=1e3)||Vec3::from_array(v).length_squared()<1e-6){return Err("camera.up needs a direction".into())}
        crate::sequence::lights::validate(&self.film_lights)?;
        crate::validate_clip_planes(self.near_meters,self.far_meters)?;
        crate::validate_viewmodel(self.viewmodel_fov,self.viewmodel_near_meters)?;
        if self.eye.iter().chain(&self.target).any(|x|!x.is_finite()||x.abs()>100_000.)||(Vec3::from_array(self.eye)-Vec3::from_array(self.target)).length_squared()<0.0001
            ||!(5.0..=155.).contains(&self.fov)||self.roll.abs()>100.||!(0.0..=100_000.).contains(&self.focus){
            return Err("camera requires distinct eye and target, FOV 5–155 degrees and finite roll/focus".into())
        }
        Ok(())
    }
    /// What is up in the picture before `roll` turns it.
    pub fn upright(&self)->Vec3{
        upright(self.up,(Vec3::from_array(self.target)-Vec3::from_array(self.eye)).normalize_or(Vec3::NEG_Z))
    }
    pub fn interpolated(&self,old:&Self,alpha:f32)->Self{
        if self.cut||alpha>=1.{return self.clone()}
        let blend=|a,b|(Vec3::from_array(a).lerp(Vec3::from_array(b),alpha)).to_array();
        let lerp=|a:f32,b:f32|a+(b-a)*alpha;
        let clip=|a:Option<f32>,b:Option<f32>,d:f32|match (a,b){(None,None)=>None,_=>Some(lerp(a.unwrap_or(d),b.unwrap_or(d)))};
        let grade=match (old.grade,self.grade){(Some(a),Some(b))=>Some(a.blend(b,alpha)),_=>self.grade};
        let optics=match (old.optics,self.optics){(Some(a),Some(b))=>Some(a.blend(b,alpha)),_=>self.optics};
        let mut arm=self.arm.clone();
        if let (Some(now),Some(before))=(&mut arm,&old.arm){now.interpolate_subjects(before,alpha)}
        let gains=match (old.gains,self.gains){(None,None)=>None,(a,b)=>Some(a.unwrap_or_default().blend(b.unwrap_or_default(),alpha))};
        let up=match (old.up,self.up){
            (None,None)=>None,
            _=>Some(old.upright().lerp(self.upright(),alpha)).filter(|v|v.length_squared()>1e-4).map(|v|v.normalize().to_array()).or(self.up),
        };
        let viewmodel_fov=match (old.viewmodel_fov,self.viewmodel_fov){
            (None,None)=>None,
            (Some(a),Some(b))=>Some(lerp(a,b)),
            (Some(a),None)=>Some(lerp(a,self.fov.clamp(10.,120.))),
            (None,Some(b))=>Some(lerp(old.fov.clamp(10.,120.),b)),
        };
        let probe_target=match (old.probe_target,self.probe_target){
            (None,None)=>None,
            (a,b)=>Some(blend(a.unwrap_or(old.target),b.unwrap_or(self.target))),
        };
        let result=Self{grade,optics,arm,gains,up,probe_target,eye:blend(old.eye,self.eye),target:blend(old.target,self.target),fov:lerp(old.fov,self.fov),
            roll:lerp(old.roll,self.roll),focus:lerp(old.focus,self.focus),
            near_meters:clip(old.near_meters,self.near_meters,crate::DEFAULT_NEAR_METERS),
            far_meters:clip(old.far_meters,self.far_meters,crate::DEFAULT_FAR_METERS),
            viewmodel_fov,
            viewmodel_near_meters:clip(old.viewmodel_near_meters,self.viewmodel_near_meters,crate::DEFAULT_VIEWMODEL_NEAR_METERS),
            viewmodel:self.viewmodel,cut:false,film_lights:crate::sequence::lights::blend(&self.film_lights,&old.film_lights,alpha)};
        if result.validate().is_ok(){result}else{self.clone()}
    }
}

/// The up axis of a view. One along the view itself doesn't count.
pub fn upright(up:Option<[f32;3]>,ahead:Vec3)->Vec3{
    let own=up.map(|v|Vec3::from_array(v).normalize_or_zero()).filter(|v|ahead.cross(*v).length_squared()>1e-8);
    own.unwrap_or(if ahead.y.abs()>0.99995{Vec3::NEG_Z}else{Vec3::Y})
}

#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase")]
pub struct Arcade{
    #[serde(default,skip_serializing_if="crate::audio::Transport::is_empty")]
    pub sounds:crate::audio::Transport,
    #[serde(default,skip_serializing_if="crate::audio::SoundTimeline::is_empty")]
    pub sound_timeline:crate::audio::SoundTimeline,
    #[serde(default,skip_serializing_if="Option::is_none")]pub navigation:Option<crate::navigation::walk::Agents>,
    #[serde(default,skip_serializing_if="Option::is_none")]pub level:Option<crate::levels::Active>,
    #[serde(default,skip_serializing_if="crate::plugin::PluginStates::is_empty")]pub native_states:crate::plugin::PluginStates,
    #[serde(default,skip_serializing_if="Option::is_none")]pub npc:Option<crate::npc::Storage>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub locks:Option<Locks>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub weather:Option<crate::climate::Weather>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub weather_blend:Option<crate::climate::Transition>,
    pub state:crate::Lent<Value>,pub ui:Value,
    pub camera:Lens,pub previous_camera:Lens,
    #[serde(default,skip_serializing_if="Vec::is_empty")]pub views:Vec<SeatView>,
    #[serde(default,skip_serializing_if="Vec::is_empty")]pub previous_views:Vec<SeatView>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub render_targets:BTreeMap<String,RenderTargetState>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub previous_render_targets:BTreeMap<String,RenderTargetState>,
    pub controls:BTreeMap<String,i16>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub seat_controls:BTreeMap<u8,BTreeMap<String,i16>>,
    /// Per-tick quantized sub-tick action offsets (`0..=1000`, representing `[0.0, 1.0]`).
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub subtick:BTreeMap<String,u16>,
    #[serde(default,skip_serializing_if="Option::is_none")]pub xr:Option<xr::XrState>,
    pub physics:Physics,
    pub poses:crate::Shared<Presentation>,
    pub previous:crate::Patched<Presentation>,
    /// Parent-relative local transforms for Scene Graph child entities (empty in v1).
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]
    pub locals:BTreeMap<String,Transform>,
    /// Actors that a `flight` moves.
    #[serde(default,skip_serializing_if="crate::shared::none")]
    pub flights:crate::Shared<flight::Flight>,
    #[serde(default,skip_serializing_if="crate::visual::joints::History::is_empty")]
    pub joint_layers:crate::visual::joints::History,
    /// The sequence that the game plays.
    #[serde(default,skip_serializing_if="Option::is_none")]pub cutscene:Option<Box<Cutscene>>,
    pub hits:Value,
    #[serde(default,skip_serializing_if="crate::params::RuntimeParams::is_empty")]pub params:crate::params::RuntimeParams,
    #[serde(default,skip_serializing_if="Option::is_none")]pub sdk:Option<crate::sdk::Storage>,
    /// Bounded world-space particle emission history (only populated for `space: "world"` emitters).
    #[serde(default,skip_serializing_if="crate::shared::none")]pub emitter_trails:crate::Shared<crate::particles::EmitterTrail>,
    /// Presentation-only births that the trails above leave out. Never serialized, hashed or compared.
    #[serde(skip)]pub emission:crate::particles::Ledger,
    /// Per-tick runtime parameter overrides for authored `game.gpu.materials` and `passes`.
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub material_params:BTreeMap<String,[f32;4]>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub previous_material_params:BTreeMap<String,[f32;4]>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub pass_params:BTreeMap<String,[f32;4]>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub previous_pass_params:BTreeMap<String,[f32;4]>,
    /// Per-tick runtime named parameter overrides for authored `Project.materials` and `material_instances`.
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub named_material_params:BTreeMap<String,BTreeMap<String,crate::materials::ParamValue>>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub previous_named_material_params:BTreeMap<String,BTreeMap<String,crate::materials::ParamValue>>,
    /// Deterministic dynamically spawned projected decals.
    #[serde(default,skip_serializing_if="RuntimeDecals::is_empty")]pub decals:RuntimeDecals,
    /// Volumes pressing foliage down, authored and scripted. Visual only.
    #[serde(default,skip_serializing_if="RuntimeBends::is_empty")]pub bends:RuntimeBends,
    #[serde(skip)]pub last_cuts:seats::LastCuts,
    /// Presentation-only debug primitives from the last step. Never serialized, hashed or compared.
    #[serde(skip)]pub debug:crate::debug_draw::Layer,
    /// Non-authoritative live simulation budget watermarks for F1 telemetry.
    #[serde(skip)]pub telemetry:crate::BudgetTelemetry,
}
// Only finite validated numbers enter an authoritative frame.
impl Eq for Arcade{}
#[derive(Debug,Deserialize,Default)]
#[serde(default,rename_all="camelCase",deny_unknown_fields)]
struct ActorBatch{
    ids:Vec<String>,
    translations:Option<Vec<[f32;3]>>,
    rotations:Option<Vec<[f32;4]>>,
    scales:Option<Vec<[f32;3]>>,
    visibles:Option<Vec<bool>>,
    section_masks:Option<Vec<u32>>,
    snap:bool,
}
#[derive(Debug,Deserialize,Default)]
#[serde(default,rename_all="camelCase",deny_unknown_fields)]
struct Changes{
    level:Option<crate::levels::Directive>,
    distant:BTreeMap<String,crate::levels::cells::Command>,
    npc:Option<crate::npc::Changes>,
    weather:Option<crate::climate::WeatherEdit>,
    state:Option<Value>,camera:Option<Lens>,ui:Option<Value>,
    params:BTreeMap<String,Value>,
    triggers:Vec<Value>,
    actors:BTreeMap<String,Change>,
    actor_batches:Vec<ActorBatch>,
    /// Named physics joint to the fields of its kind to change.
    joints:BTreeMap<String,Value>,
    events:Vec<Signal>,
    sounds:Vec<Value>,
    rumble:Vec<haptics::Rumble>,
    views:Option<Vec<SeatView>>,
    render_targets:BTreeMap<String,RenderTargetChange>,
    queries:BTreeMap<String,Value>,
    materials:BTreeMap<String,Option<[f32;4]>>,
    #[serde(default,rename="materialParams")]
    material_params:BTreeMap<String,BTreeMap<String,Option<crate::materials::ParamValue>>>,
    passes:BTreeMap<String,Option<[f32;4]>>,
    decals:Option<decals::DecalChanges>,
    bends:Option<bends::BendChanges>,
    sequence:Option<cutscene::Order>,
    finish:Option<Finish>,
    debug:Option<Value>,
    progress:Option<Value>,
}
impl Changes{
    fn from_json(mut data:Value)->Result<Self>{
        // Reading a value from a value builds all of it again, so these two move.
        let [state,ui]=["state","ui"].map(|k|data.get_mut(k).map(Value::take).filter(|v|!v.is_null()));
        // There can be hundreds of actors, and each stands for itself.
        const MANY:usize=64;
        let mut actors=match data.get_mut("actors"){
            Some(Value::Object(rows)) if rows.len()>=MANY=>std::mem::take(rows).into_iter().map(|(id,v)|(id,v,None)).collect::<Vec<_>>(),
            _=>vec![],
        };
        crate::parallel::par_for_each_mut_chunks(&mut actors,MANY,8,|_,rows|for (_,v,change) in rows{*change=Some(serde_json::from_value(v.take()))});
        let wrong=|e:serde_json::Error|format!("step result: {e}");
        let mut changes:Self=serde_json::from_value(data).map_err(wrong)?;
        (changes.state,changes.ui)=(state,ui);
        for (id,_,change) in actors{changes.actors.insert(id,change.unwrap().map_err(wrong)?);}
        Ok(changes)
    }
}
#[derive(Debug,Deserialize)]
#[serde(deny_unknown_fields)]
struct Finish{win:bool,reason:String}
#[derive(Debug,Deserialize)]
#[serde(deny_unknown_fields)]
struct Signal{kind:String,#[serde(default)]detail:Value}
fn parse_hex_tint(s:&str)->Result<[f32;3]>{
    if !valid_color(s){return Err(format!("tint color {s:?} must be #RRGGBB or [r, g, b]"))}
    let hex=u32::from_str_radix(&s[1..],16).map_err(|_|format!("invalid tint color {s:?}"))?;
    let linear=|shift:u32|{let c=((hex>>shift)&0xff) as f32/255.;c*c};
    Ok([linear(16),linear(8),linear(0)])
}
pub(super) fn deserialize_tint<'de,D:serde::Deserializer<'de>>(d:D)->std::result::Result<Option<[f32;3]>,D::Error>{
    struct TintVisitor;
    impl<'de> serde::de::Visitor<'de> for TintVisitor{
        type Value=Option<[f32;3]>;
        fn expecting(&self,f:&mut std::fmt::Formatter)->std::fmt::Result{
            f.write_str("a #RRGGBB color string or [r, g, b] linear RGB array")
        }
        fn visit_unit<E:serde::de::Error>(self)->std::result::Result<Self::Value,E>{Ok(None)}
        fn visit_none<E:serde::de::Error>(self)->std::result::Result<Self::Value,E>{Ok(None)}
        fn visit_some<D:serde::Deserializer<'de>>(self,d:D)->std::result::Result<Self::Value,D::Error>{
            deserialize_tint(d)
        }
        fn visit_str<E:serde::de::Error>(self,v:&str)->std::result::Result<Self::Value,E>{
            parse_hex_tint(v).map(Some).map_err(E::custom)
        }
        fn visit_seq<A:serde::de::SeqAccess<'de>>(self,mut seq:A)->std::result::Result<Self::Value,A::Error>{
            let Some(r)=seq.next_element::<f32>()? else{return Err(serde::de::Error::invalid_length(0,&self))};
            let Some(g)=seq.next_element::<f32>()? else{return Err(serde::de::Error::invalid_length(1,&self))};
            let Some(b)=seq.next_element::<f32>()? else{return Err(serde::de::Error::invalid_length(2,&self))};
            if seq.next_element::<serde::de::IgnoredAny>()?.is_some(){
                return Err(serde::de::Error::invalid_length(4,&self));
            }
            Ok(Some([r,g,b]))
        }
    }
    d.deserialize_any(TintVisitor)
}
fn deserialize_opt_frame<'de,D:serde::Deserializer<'de>>(d:D)->std::result::Result<Option<Option<String>>,D::Error>{
    Option::<String>::deserialize(d).map(Some)
}
pub(super) fn deserialize_nullable<'de,T:Deserialize<'de>,D:serde::Deserializer<'de>>(d:D)->std::result::Result<Option<Option<T>>,D::Error>{
    Option::<T>::deserialize(d).map(Some)
}
#[derive(Debug,Deserialize,Default)]
#[serde(default,rename_all="camelCase",deny_unknown_fields)]
pub(crate) struct Change{
    navigate:Option<crate::navigation::walk::Goal>,
    #[serde(default,deserialize_with="deserialize_nullable")]flight:Option<Option<flight::Order>>,
    light:Option<illumination::LightEdit>,emitter:Option<illumination::EmitterEdit>,
    animation:Option<Box<crate::visual::AnimationChange>>,
    translation:Option<[f32;3]>,rotation:Option<[f32;4]>,scale:Option<[f32;3]>,
    visible:Option<bool>,section_mask:Option<u32>,#[serde(deserialize_with="deserialize_tint")]tint:Option<[f32;3]>,clip:Option<String>,seconds:Option<f32>,
    emission:Option<f32>,opacity:Option<f32>,sort_offset:Option<f32>,
    #[serde(default,deserialize_with="deserialize_nullable")]billboard:Option<Option<Billboard>>,
    #[serde(default,deserialize_with="deserialize_nullable")]roughness:Option<Option<f32>>,
    #[serde(default,deserialize_with="deserialize_nullable")]metallic:Option<Option<f32>>,
    #[serde(default,deserialize_with="deserialize_nullable")]wetness:Option<Option<f32>>,
    #[serde(default,deserialize_with="deserialize_nullable")]wetness_direct:Option<Option<bool>>,
    #[serde(default,deserialize_with="deserialize_nullable")]layer_blend:Option<Option<f32>>,
    #[serde(default,deserialize_with="deserialize_nullable")]layer_blend_offset:Option<Option<f32>>,
    materials:Option<BTreeMap<String,Option<MaterialOverridePatch>>>,
    enabled:Option<bool>,snap:bool,
    #[serde(default,deserialize_with="deserialize_opt_frame")]
    frame:Option<Option<String>>,
    velocity:Option<[f32;3]>,angular_velocity:Option<[f32;3]>,
    impulse:Option<[f32;3]>,force:Option<[f32;3]>,torque:Option<[f32;3]>,
    mass:Option<f32>,inertia:Option<[f32;3]>,inertia_orientation:Option<[f32;4]>,center_of_mass:Option<[f32;3]>,
    mass_properties:Option<physics::MassProperties>,
    actions:Vec<BodyAction>,
}
impl Change {
    // All property fields constitute one mutation before other body actions.
    fn take_mass(&mut self)->Result<Option<physics::MassProperties>>{
        let short=physics::MassProperties{
            mass:self.mass.take(),inertia:self.inertia.take(),inertia_orientation:self.inertia_orientation.take(),
            center_of_mass:self.center_of_mass.take(),
            ..Default::default()
        };
        let mut patch=self.mass_properties.take();
        if !short.empty() && patch.replace(short).is_some(){return Err("conflicting mass property writes".into())}
        let mut duplicate=false;
        self.actions.retain(|a|{
            if let BodyAction::MassProperties(v)=a{duplicate|=patch.replace(*v).is_some();false}else{true}
        });
        if duplicate{return Err("conflicting mass property writes".into())}
        Ok(patch)
    }
}
impl Presentation{
    pub fn sample(&self,old:&Self,t:f32)->Self{
        if t>=1.||self.visible!=old.visible{return self.shown()}
        // Blending two equal values may still change their last bit, a different
        // one for every t. What rests keeps its exact pose, so its shadow can
        // be told to be the same.
        let mix=|a:[f32;3],b:[f32;3]|if a==b{b}else{Vec3::from_array(a).lerp(Vec3::from_array(b),t).to_array()};
        let opt_lerp=|a:Option<f32>,b:Option<f32>|match (a,b){
            (Some(a),Some(b))=>Some(a+(b-a)*t),
            (_,b)=>b,
        };
        let rotation=if old.rotation==self.rotation{self.rotation}else{Quat::from_array(old.rotation).slerp(Quat::from_array(self.rotation),t).to_array()};
        let jumped=self.animation.as_ref().and_then(|a|a.locomotion.as_ref()).is_some_and(|g|g.jumped);
        let sec=if !jumped&&self.clip==old.clip&&self.seconds>=old.seconds{old.seconds+(self.seconds-old.seconds)*t}else{self.seconds};
        // Clone only what carries over. In particular, interpolation already
        // makes its own copy of the animation, light and material overrides.
        let mut shown=Self{light:self.light.as_ref().map(|v|v.interpolate(old.light.as_ref().unwrap_or(v),t)),animation:crate::visual::interpolate(self,old,t),translation:mix(old.translation,self.translation),rotation,scale:mix(old.scale,self.scale),
            seconds:sec,tint:mix(old.tint,self.tint),emission:old.emission+(self.emission-old.emission)*t,
            opacity:old.opacity+(self.opacity-old.opacity)*t,
            sort_offset:old.sort_offset+(self.sort_offset-old.sort_offset)*t,
            roughness:opt_lerp(old.roughness,self.roughness),
            metallic:opt_lerp(old.metallic,self.metallic),
            wetness:opt_lerp(old.wetness,self.wetness),
            layer_blend:opt_lerp(old.layer_blend,self.layer_blend),
            layer_blend_offset:opt_lerp(old.layer_blend_offset,self.layer_blend_offset),
            materials:crate::visual::interpolate_material_overrides(&self.materials,&old.materials,t),
            emitter:self.emitter.clone(),staged:self.staged.clone(),visible:self.visible,section_mask:self.section_mask,
            clip:self.clip.clone(),billboard:self.billboard,wetness_direct:self.wetness_direct,pieces:self.pieces.clone()};
        shown.stage(old.staged.as_deref(),t);
        shown
    }
    fn validate(&self)->Result<()>{
        let ok=|a:&[f32],lo,hi|a.iter().all(|v| (lo..=hi).contains(v));
        if self.billboard.is_some_and(|b|!b.valid()){return Err("invalid billboard anchor, roll, sortCenter or clearance".into())}
        if !ok(&self.translation,-100_000.,100_000.)||!ok(&self.scale,0.0001,1000.)||!ok(&self.tint,0.,64.)||
            !ok(&[self.emission],0.,1e4)||!ok(&[self.opacity],0.,1.)||!ok(&[self.seconds],0.,1e6)||
            !ok(&[self.sort_offset],-crate::visual::MAX_SORT_OFFSET,crate::visual::MAX_SORT_OFFSET)||
            self.roughness.is_some_and(|v|!(0.0..=1.0).contains(&v))||
            self.metallic.is_some_and(|v|!(0.0..=1.0).contains(&v))||
            self.wetness.is_some_and(|v|!(0.0..=1.0).contains(&v))||
            self.layer_blend.is_some_and(|v|!(0.0..=1.0).contains(&v))||
            self.layer_blend_offset.is_some_and(|v|!(-1.0..=1.0).contains(&v))||
            (self.layer_blend.is_some()&&self.layer_blend_offset.is_some())||
            !(0.999..=1.001).contains(&Quat::from_array(self.rotation).length_squared())||self.clip.as_ref().is_some_and(|s| s.len()>crate::visual::MAX_CLIP_NAME){
            return Err("invalid dynamic transform, material or animation value".into())
        }
        crate::visual::validate_material_overrides(&self.materials)?;
        Ok(())
    }
}
fn unmoved(x:&f32)->bool{*x==0.}
fn apply_visual_material(pose:&mut Presentation,c:&Change)->Result<()>{
    if c.layer_blend.flatten().is_some()&&c.layer_blend_offset.flatten().is_some(){
        return Err("cannot set both layerBlend and layerBlendOffset in the same change".into());
    }
    if let Some(v)=c.sort_offset{pose.sort_offset=v;}
    if let Some(v)=c.billboard{pose.billboard=v;}
    if let Some(v)=c.roughness{pose.roughness=v;}
    if let Some(v)=c.metallic{pose.metallic=v;}
    if let Some(v)=c.wetness{pose.wetness=v;}
    if let Some(v)=c.wetness_direct{pose.wetness_direct=v;}
    if let Some(v)=c.layer_blend{
        pose.layer_blend=v;
        if v.is_some(){pose.layer_blend_offset=None;}
    }
    if let Some(v)=c.layer_blend_offset{
        pose.layer_blend_offset=v;
        if v.is_some(){pose.layer_blend=None;}
    }
    Ok(())
}
impl Arcade{
    pub fn start(p:&Project,stage:&Stage,config:&Play)->Result<Self>{
        Self::start_with_seed(p,stage,config,p.game.seed)
    }
    pub fn start_with_seed(p:&Project,stage:&Stage,config:&Play,seed:u32)->Result<Self>{
        config.validate()?;
        stage.native_plugins.validate_enabled(p.game.plugin_configs.keys())?;
        if !config.physics.hit_regions.is_empty(){stage.animated_models.as_ref().map_err(Clone::clone)?;}
        let mut native_states=crate::plugin::PluginStates::new();
        let null_config=Value::Null;
        for plugin in stage.native_plugins.iter(){
            if plugin.is_active(p){
                let plugin_config=p.game.plugin_configs.get(plugin.id()).unwrap_or(&null_config);
                let ctx=crate::plugin::InitCtx{project:p,config:plugin_config,seed};
                let state=plugin.init_on_stage(&ctx,stage).map_err(|e|format!("plugin {}.init: {e}",plugin.id()))?;
                native_states.insert(plugin.id().to_owned(),state);
            }
        }
        let navigation=stage.walk.as_ref().map_err(Clone::clone)?.as_ref().map(|_|crate::navigation::walk::Agents::default());
        let camera=p.scene.entities.iter().find_map(|e|e.components.camera.as_ref().map(|lens|{
            Lens{eye:p.position(e),target:lens.target,fov:lens.fov,near_meters:lens.near_meters,far_meters:lens.far_meters,
                viewmodel_fov:lens.viewmodel_fov,viewmodel_near_meters:lens.viewmodel_near_meters,viewmodel:lens.viewmodel,
                grade:lens.grade,optics:lens.optics,arm:None,roll:0.,up:None,focus:0.,probe_target:None,cut:true,film_lights:vec![],gains:None}
        })).ok_or("a scripted world needs an opening Camera")?;
        camera.validate()?;
        let mut physics=Physics::with_body_limit(config.physics.clone(),stage.budgets.world.bodies)?.limit_pairs(stage.budgets.world.pairs);
        // Building the trees of large meshes takes longest, and none needs another.
        let meshes:Vec<_>=p.scene.entities.iter().filter_map(|e|e.components.body.as_ref()).filter(|b|matches!(b.shape,Shape::Mesh{..})).collect();
        let _ready=crate::parallel::par_map_indexed(&meshes,2,|_,b|crate::physics::Ready::of(b));
        let mut poses=BTreeMap::new();
        let mut locals=BTreeMap::new();
        for e in &p.scene.entities{
            if let Some(cfg)=&e.components.ragdoll{cfg.validate().map_err(|err|format!("{}.Ragdoll: {err}",e.id))?;}
        }
        let init_ragdoll=|id:&str,c:&Components|->Option<crate::visual::Animation>{
            c.ragdoll.as_ref().and_then(crate::visual::ragdoll::Ragdoll::from_config).map(|mut r|{
                if let Some(link)=config.physics.ragdolls.iter().find(|l|l.actor==id){
                    r.node_regions=link.node_regions();
                }
                crate::visual::Animation{ragdoll:Some(Box::new(r)),..Default::default()}
            })
        };
        if stage.hierarchy.enabled{
            let by_id:BTreeMap<&str,&Entity>=p.scene.entities.iter().map(|e|(e.id.as_str(),e)).collect();
            for id in stage.hierarchy.order(){
                let Some(e)=by_id.get(id.as_str())else{continue};
                let Some(actor)=stage.actors.get(&e.id)else{continue};
                let c=&e.components;
                let (t,rotation,scale)=if let Some(pid)=stage.hierarchy.parent(&e.id){
                    let local=Transform{
                        translation:c.transform.translation,
                        rotation:Quat::from_array(c.transform.rotation).normalize().to_array(),
                        scale:c.transform.scale,
                    };
                    let parent_pose=poses.get(pid).ok_or_else(||format!("{}: missing parent pose {pid}",e.id))?;
                    let world=compose_world_pose(parent_pose,&local);
                    locals.insert(e.id.clone(),local);
                    world
                }else{
                    let mut t=c.transform.translation;
                    t[1]+=stage.terrain.height(t[0],t[2]);
                    let rotation=Quat::from_array(c.transform.rotation).normalize().to_array();
                    (t,rotation,c.transform.scale)
                };
                if let Some(b)=&c.body{physics.insert(&e.id,b,t,rotation)?;}
                let animation=init_ragdoll(&e.id,c);
                let pose=Presentation{light:c.light.as_ref().map(|v|v.runtime()),emitter:c.emitter.as_ref().map(Into::into),animation,translation:t,rotation,scale,visible:!actor.hidden&&c.visual.as_ref().is_none_or(|v|v.visible),
                    section_mask:c.visual.as_ref().map_or(u32::MAX,|v|v.section_mask),
                    clip:c.visual.as_ref().and_then(|v|v.clip.clone()),..Default::default()};
                pose.validate()?;
                poses.insert(e.id.clone(),pose);
            }
        }else{
            let by_id:BTreeMap<&str,&Entity>=p.scene.entities.iter().map(|e|(e.id.as_str(),e)).collect();
            for e in &p.scene.entities{
                let c=&e.components;
                let Some(actor)=stage.actors.get(&e.id)else{continue};
                let (t,rotation,scale)=if e.parent.is_some(){
                    if c.body.as_ref().is_some_and(|b|b.kind!=BodyKind::Static){
                        return Err(format!("{}: Body belongs on scene roots",e.id))
                    }
                    // Static child colliders (e.g. geometry.interior / streamed prefabs) and parented
                    // Driver entities compose their authoritative world pose along their ancestor chain.
                    let mut chain=vec![e];
                    let mut cur=e.parent.as_deref();
                    while let Some(pid)=cur{
                        let par=*by_id.get(pid).ok_or_else(||format!("{}: missing parent {pid}",e.id))?;
                        chain.push(par);
                        cur=par.parent.as_deref();
                    }
                    chain.reverse();
                    let root=chain[0];
                    let mut wt=Vec3::from_array(root.components.transform.translation);
                    wt.y+=stage.terrain.height(wt.x,wt.z);
                    let mut wq=Quat::from_array(root.components.transform.rotation).normalize();
                    let mut ws=Vec3::from_array(root.components.transform.scale);
                    for node in &chain[1..]{
                        let tr=&node.components.transform;
                        wt+=wq*(ws*Vec3::from_array(tr.translation));
                        wq=(wq*Quat::from_array(tr.rotation).normalize()).normalize();
                        ws*=Vec3::from_array(tr.scale);
                    }
                    (wt.to_array(),wq.to_array(),ws.to_array())
                }else{
                    let mut t=c.transform.translation;
                    t[1]+=stage.terrain.height(t[0],t[2]);
                    let rotation=Quat::from_array(c.transform.rotation).normalize().to_array();
                    (t,rotation,c.transform.scale)
                };
                if let Some(b)=&c.body{physics.insert(&e.id,b,t,rotation)?;}
                let animation=init_ragdoll(&e.id,c);
                let pose=Presentation{light:c.light.as_ref().map(|v|v.runtime()),emitter:c.emitter.as_ref().map(Into::into),animation,translation:t,rotation,scale,visible:!actor.hidden&&c.visual.as_ref().is_none_or(|v|v.visible),
                    section_mask:c.visual.as_ref().map_or(u32::MAX,|v|v.section_mask),
                    clip:c.visual.as_ref().and_then(|v|v.clip.clone()),..Default::default()};
                pose.validate()?;
                poses.insert(e.id.clone(),pose);
            }
        }
        config.cell_solids.install(&mut physics)?;
        physics.validate()?;
        let state=if config.state.is_null(){json!({})}else{config.state.clone()};
        let params=crate::params::RuntimeParams::start(&config.params,&config.triggers)?;
        let mut telemetry=crate::BudgetTelemetry::default();
        let (total,active,sleeping,static_b)=physics.body_counts();
        telemetry.record_physics(total,active,sleeping,static_b);
        let mut render_targets=BTreeMap::new();
        for e in &p.scene.entities{
            if let Some(rt)=&e.components.render_target{
                if render_targets.len()>=crate::MAX_RENDER_TARGETS{
                    return Err(format!("at most {} render targets",crate::MAX_RENDER_TARGETS));
                }
                let state=RenderTargetState{
                    eye:p.position(e),
                    target:rt.target,
                    fov:rt.fov,
                    roll:rt.roll,
                    near_meters:rt.near_meters,
                    far_meters:rt.far_meters,
                    active:rt.active,
                    cut:true,
                    exposure:rt.exposure,
                    every:rt.every,
                    refresh_serial:0,
                };
                state.validate().map_err(|err|format!("{}.RenderTarget: {err}",e.id))?;
                render_targets.insert(e.id.clone(),state);
            }
        }
        let previous_render_targets=render_targets.clone();
        let poses=crate::Shared::from(poses);
        let bends=RuntimeBends::start(p,|x,z|stage.terrain.height(x,z),&poses)?;
        let mut game=Self{sounds:Default::default(),sound_timeline:Default::default(),level:crate::levels::Active::start(stage),navigation,native_states,npc:None,sdk:None,locks:None,weather:None,weather_blend:None,cutscene:None,physics,joint_layers:Default::default(),previous:poses.clone().into(),poses,locals,camera:camera.clone(),previous_camera:camera,views:vec![],previous_views:vec![],render_targets,previous_render_targets,state:state.into(),
            ui:json!({}),controls:Default::default(),seat_controls:Default::default(),subtick:Default::default(),xr:None,hits:json!({}),params,flights:Default::default(),emitter_trails:Default::default(),emission:Default::default(),material_params:BTreeMap::new(),previous_material_params:BTreeMap::new(),pass_params:BTreeMap::new(),previous_pass_params:BTreeMap::new(),named_material_params:BTreeMap::new(),previous_named_material_params:BTreeMap::new(),decals:RuntimeDecals::default(),bends,last_cuts:Default::default(),debug:Default::default(),telemetry};
        if let Some(plan)=&stage.plan{plan.start(&mut game,stage)?}
        if let Some(plan)=&stage.npc{game.npc=Some(crate::npc::Storage::start(plan,&game,&stage.terrain)?)}
        game.center_cells(stage)?;
        game.record_emitter_trails(stage,0);
        if stage.level.as_ref().is_some_and(|l|l.stream.is_some()){game.refresh_plugins(stage)?}
        Ok(game)
    }
    /// See `SimPlugin::refresh`.
    pub(crate) fn refresh_plugins(&mut self,stage:&Stage)->Result<()>{
        for plugin in stage.native_plugins.iter(){
            if let Some(state)=self.native_states.get_raw_mut(plugin.id()){
                plugin.refresh(state,stage,&self.physics).map_err(|e|format!("plugin {}.refresh: {e}",plugin.id()))?;
            }
        }
        Ok(())
    }
    /// Direct read access to the first active compiled plugin providing a `WaterField`.
    pub fn native_water_field<'a>(&'a self,stage:&'a Stage)->Option<&'a dyn crate::plugin::services::WaterField>{
        for plugin in stage.native_plugins.iter(){
            if let Some(state)=self.native_states.get_raw(plugin.id())
                && let Some(field)=plugin.water_field(state)
            {
                return Some(field);
            }
        }
        None
    }
    pub(crate) fn step_bodies(
        &mut self,
        stage: &Stage,
        tick: u32,
        locks: &Locks,
    ) -> Result<()> {
        let native_water = stage.native_plugins.iter().find_map(|plugin| {
            let state = self.native_states.get_raw(plugin.id())?;
            plugin.water_field(state)
        });
        self.physics
            .step_locked(&stage.terrain, stage.water_y, tick, locks, native_water)
    }
    /// Run a compiled plugin phase (`pre_physics`, `animation`, or `post_physics`)
    /// across all active native plugins in topological `PluginRegistry` order.
    pub(crate) fn run_native_phase(&mut self,stage:&Stage,tick:u32,seed:u32,phase:crate::plugin::NativePhase)->Result<()>{
        if self.native_states.is_empty(){return Ok(())}
        let dt=1.0/crate::HZ as f32;
        let (mut active,extra)=self.native_states.take_for_registry(&stage.native_plugins);
        let mut result=Ok(());
        for plugin in stage.native_plugins.iter(){
            let id=plugin.id();
            let Some(mut state)=active.remove(id) else{continue};
            let mut ctx=crate::plugin::TickCtx{
                tick,
                dt,
                seed,
                stage,
                physics:&mut self.physics,
                poses:&mut self.poses,
                other_states:&active,
                registry:&stage.native_plugins,
            };
            let step_res=match phase{
                crate::plugin::NativePhase::PrePhysics=>plugin.pre_physics(state.as_mut(),&mut ctx),
                crate::plugin::NativePhase::Animation=>plugin.animation(state.as_mut(),&mut ctx),
                crate::plugin::NativePhase::PostPhysics=>plugin.post_physics(state.as_mut(),&mut ctx),
            };
            active.insert(id,state);
            if let Err(err)=step_res{
                result=Err(format!("plugin {id}.{phase} at tick {tick}: {err}"));
                break;
            }
        }
        self.native_states.restore_from_registry(active,extra);
        result
    }
    /// Execute a queued Psychoscript command on an active compiled plugin.
    pub(crate) fn run_native_command(&mut self,stage:&Stage,tick:u32,seed:u32,plugin_id:&str,method:&str,args:&Value)->Result<Value>{
        let plugin=stage.native_plugins.get(plugin_id).ok_or_else(||format!("unknown plugin {plugin_id}"))?;
        let id=plugin.id();
        if !self.native_states.contains(id){
            return Err(format!("inactive plugin {plugin_id}"));
        }
        if stage.native_plugins.script_mode(id,method)==Some(crate::plugin::ScriptMethodMode::Query){
            return Err(format!("{plugin_id}.{method} is a query, not a command"));
        }
        let dt=1.0/crate::HZ as f32;
        let (mut active,extra)=self.native_states.take_for_registry(&stage.native_plugins);
        let mut state=active.remove(id).ok_or_else(||format!("inactive plugin {plugin_id}"))?;
        let mut ctx=crate::plugin::TickCtx{
            tick,
            dt,
            seed,
            stage,
            physics:&mut self.physics,
            poses:&mut self.poses,
            other_states:&active,
            registry:&stage.native_plugins,
        };
        let res=plugin
            .script_command(state.as_mut(),method,args,&mut ctx)
            .map_err(|e|format!("{plugin_id}.{method}: {e}"));
        active.insert(id,state);
        self.native_states.restore_from_registry(active,extra);
        res
    }
    pub(crate) fn check_carry_plugins(
        native_states:&crate::plugin::PluginStates,
        carry:&crate::levels::Carry,
    )->Result<()>{
        for id in &carry.extensions{
            if !native_states.contains(id){
                return Err(format!("inactive simulation extension {id}"));
            }
        }
        Ok(())
    }
    /// Where an actor is while it is resident, shown and its body enabled.
    pub(crate) fn standing(&self,id:&str)->Option<([f32;3],[f32;4])>{
        let pose=self.poses.get(id).filter(|p|p.visible)?;
        let here=self.physics.pose(id).is_none_or(|b|b.enabled)&&self.sdk.as_ref().is_none_or(|s|s.members.contains_key(id));
        here.then_some((pose.translation,pose.rotation))
    }
    /// Bend volumes follow their actors' final poses and ease one tick.
    pub(crate) fn advance_bends(&mut self){
        let (poses,physics)=(&self.poses,&self.physics);
        self.bends.advance(|id|{
            let mut pose=poses.get(id)?.clone();
            pose.visible&=physics.pose(id).is_none_or(|b|b.enabled);
            Some(pose)
        });
    }
    pub(crate) fn record_emitter_trails<'s>(&mut self,stage:&'s Stage,tick:u32){
        use crate::particles::{EmitterTrail,Scale,Space};
        use crate::shared::Along;
        type Job<'s,'a>=(&'s EmitterSpec,&'a mut EmitterTrail,Option<&'a EmitterTrail>);
        let (physics,poses,previous,members,ledger)=(&self.physics,&self.poses,&self.previous,self.sdk.as_ref().map(|s|&s.members),&self.emission);
        let record=|jobs:&mut [Job<'s,'_>]|{
            // Each batch saves only the exceptional histories, in emitter order.
            // In a single-threaded player the whole table is one ordered walk.
            let width=if crate::parallel::worker_count(jobs.len(),64)==1{jobs.len().max(1)}else{16};
            // Keep each helper's hold on a draw worker brief while amortizing
            // the lookup of the first mount and the ordered cursor per batch.
            #[cfg(all(target_arch="wasm32",target_feature="atomics"))]
            let width=if jobs.len()>=512&&crate::parallel::web_helpers::available(){64}else{width};
            let mut batches=jobs.chunks_mut(width).map(|chunk|(chunk,Vec::new())).collect::<Vec<_>>();
            crate::parallel::prepare_batches(&mut batches,2,|_,(jobs,told)|{
                let first=jobs.iter().find_map(|(spec,_,_)|spec.mount_actor.as_deref()).unwrap_or("");
                let mut mounts=Mounts{poses:Along::from(poses,first),before:previous.along(first),members:members.map(|m|Along::from(m,first)),last:None};
                // Mount IDs are ordered, possibly repeated. Physics may contain
                // none of them. Walk it once for dense chunks only.
                let mut bodies=physics.poses().peekable();
                let dense=jobs.len().saturating_mul(4)>=physics.len();
                let mut enabled=|id:&str|{
                    if !dense{return physics.pose(id).is_none_or(|b|b.enabled)}
                    while bodies.next_if(|(key,_)|*key<id).is_some(){}
                    bodies.peek().is_none_or(|&(key,body)|key!=id||body.enabled)
                };
                let mut last_color=None;
                for &mut (spec,ref mut trail,from) in jobs.iter_mut(){
                    let old=from.unwrap_or(&**trail);
                    let mount=mounts.of(spec);
                    let now=Emitted::of(spec,mount,&mut enabled,old,&mut last_color);
                    // Hidden emitters keep emitting for the renderer. Destroyed ones take
                    // their particles with them. Follow a copy from the first difference.
                    let differs=if mount.2{!now.visible&&now.rate>0.}else{old.samples.first().is_some_and(|s|s.births<old.total_births)};
                    let follows=ledger.follows(&spec.id);
                    if differs||follows{
                        let before=(!follows).then(||EmitterTrail::clone(old));
                        told.push((spec,before,mount.2.then_some(now)));
                    }
                    if let Some(from)=from{trail.refill_for_record(from,tick,&spec.config)}
                    now.record(trail,tick,now.visible,&spec.config);
                }
            });
            batches.into_iter().flat_map(|(_,told)|told).collect::<Vec<_>>()
        };
        // A steady table of world emitters can fuse the map copy and recording.
        // Check every key before any writes. Changing stages, extra rows, local
        // emitters and non-contiguous child IDs use the general pairing below.
        let copied=if self.emitter_trails.len()==stage.emitters.len(){
            self.emitter_trails.try_refill(|src,dst|{
                let mut jobs=Vec::with_capacity(src.len());
                let rows=src.iter().zip(dst.iter_mut());
                for (spec,((id,from),(other,to))) in EmitterSpec::recording_order(&stage.emitters).zip(rows){
                    if spec.config.space==Space::Local||id!=other||*id!=spec.id{return None}
                    jobs.push((spec,to,Some(from)));
                }
                Some(record(&mut jobs))
            })
        }else{None};
        let (saved,local)=if let Some(told)=copied{(told,Vec::new())}else{
            let (mut jobs,local)=loop{
                let mut jobs=Vec::with_capacity(self.emitter_trails.len().min(stage.emitters.len()));
                let mut local=Vec::new();
                let mut ordered=self.emitter_trails.iter_mut().peekable();
                let mut rest=Vec::new();
                let mut new=Vec::new();
                let mut next=0;
                for spec in EmitterSpec::recording_order(&stage.emitters){
                    if spec.config.space==Space::Local{local.push(spec);continue}
                    if let Some((_,trail))=ordered.next_if(|(id,_)|**id==spec.id){
                        jobs.push((spec,trail,None));
                        continue
                    }
                    // Children and missing or extra rows can interrupt the order of IDs.
                    // Index only the remaining trails and seek once per ordered run.
                    if rest.is_empty(){rest=ordered.by_ref().map(|(id,t)|(id,Some(t))).collect();}
                    if rest.get(next).is_none_or(|(id,_)|**id!=spec.id){
                        let Ok(at)=rest.binary_search_by(|(id,_)|(*id).cmp(&spec.id)) else{
                            new.push((spec.id.clone(),EmitterTrail::default()));
                            continue
                        };
                        next=at;
                    }
                    jobs.push((spec,rest[next].1.take().expect("duplicate emitter ID"),None));
                    next+=1;
                }
                if new.is_empty(){break (jobs,local)}
                // Only a new or restored stage needs another pass. No writes yet.
                drop(jobs);
                let expected=self.emitter_trails.len()+new.len();
                self.emitter_trails.extend(new);
                assert_eq!(self.emitter_trails.len(),expected,"duplicate emitter ID");
            };
            (record(&mut jobs),local)
        };
        if !local.is_empty(){
            let mut at=Mounts{poses:Along::new(poses),before:|_:&str|None,members:members.map(|m|Along::new(m)),last:None};
            for spec in local{
                let (pose,_,member)=at.of(spec);
                let (rate,scale)=pose.filter(|_|spec.direct).and_then(|p|p.emitter.as_ref())
                    .map_or((spec.base_rate,Scale::default()),|e|(e.rate,Scale{size:e.size,speed:e.speed}));
                self.emission.local(&spec.id,tick,member.then_some(rate),scale,spec.base_rate,&spec.config)
            }
        }
        for (spec,before,now) in saved{
            if let Some(trail)=before{self.emission.split(&spec.id,trail)}
            self.emission.world(&spec.id,now.map(|now|move |trail:&mut EmitterTrail|now.record(trail,tick,true,&spec.config)));
        }
        self.emission.recorded(tick);
    }
    /// The births of a `space:"world"` emitter as the renderer should draw them.
    pub fn emitter_trail(&self,id:&str)->Option<&crate::particles::EmitterTrail>{
        self.emission.trail(id).or_else(||self.emitter_trails.get(id))
    }
    pub fn hud(&self)->Value{
        let mut view=self.ui.clone();
        if !self.sounds.is_empty(){view["soundCursors"]=self.sounds.snapshot()}
        else if let Some(v)=view.as_object_mut(){v.remove("soundCursors");}
        view["camera"]=json!(&self.camera);
        if let Some(level)=&self.level{view["level"]=level.summary()}
        view
    }
    /// Run a physics ray, sweep, or overlap query against committed bodies,
    /// terrain, and (when `filter.hitRegions` is true) animated hit regions.
    pub fn query_physics(&self,stage:&Stage,tick:u32,query:&PhysicsQuery)->Result<Vec<physics::Hit>>{
        let frame_cache=physics::FrameQueries::default();
        let pose_cache=physics::animated::PoseCache::default();
        physics::animated::query_physics_at(stage,&self.physics,&self.poses,Some(&self.previous),tick,&frame_cache,&pose_cache,query)
    }
    /// Sample a single bound rig bone or socket in current world space.
    pub fn query_bone(&self,stage:&Stage,tick:u32,actor:&str,bone:&str)->Result<Option<physics::hit_region::BoneTransform>>{
        let pose_cache=physics::animated::PoseCache::default();
        physics::animated::query_bone(stage,&self.physics,&self.poses,tick,&pose_cache,actor,bone)
    }
    /// Sample an actor's animated hit regions in current world space.
    pub fn query_hit_regions(&self,stage:&Stage,tick:u32,actor:&str)->Result<Vec<physics::hit_region::PosedHitRegion>>{
        let pose_cache=physics::animated::PoseCache::default();
        physics::animated::query_hit_regions(stage,&self.physics,&self.poses,tick,&pose_cache,actor)
    }
    /// What a script changed without an effect on the picture.
    pub fn notices(&self,stage:&Stage)->Vec<String>{
        let rest=Presentation::default();
        stage.hierarchy.followers().filter_map(|(id,at,parented)|{
            let pose=self.poses.get(id)?;
            let moved=if let Some(local)=self.locals.get(id){local!=at}else if parented{false}else{
                let [x,y,z]=at.translation;
                (pose.translation,pose.rotation,pose.scale)!=([x,y+stage.terrain.height(x,z),z],at.rotation,at.scale)
            };
            let what=if moved{"place"}else if pose.tint!=rest.tint||pose.opacity!=rest.opacity||pose.emission!=rest.emission{"look"}else{return None};
            Some(format!("{id}: a script changed its {what}, but the picture doesn't show that. A model follows the nearest Driver or Body, its own or an ancestor's. Give {id} a Driver, which can be empty."))
        }).collect()
    }
    pub fn actor(&self,key:&str)->Option<Value>{
        let mut actor=self.raw_actor(key)?;
        if let Some(evidence)=self.npc.as_ref().and_then(|s|s.inspect(key)){actor["npc"]=evidence}
        Some(actor)
    }
    pub(crate) fn frame(&self,stage:&Stage,tick:u32,seed:u32,previous:&BTreeMap<String,i16>)->Result<Value>{
        self.frame_with_xr(stage,tick,seed,previous,self.xr.as_ref())
    }
    pub(crate) fn frame_with_xr(&self,stage:&Stage,tick:u32,seed:u32,previous:&BTreeMap<String,i16>,previous_xr:Option<&xr::XrState>)->Result<Value>{
        let (mut frame,rows,_)=self.frame_parts(stage,tick,seed,previous,previous_xr)?;
        frame["actors"]=crate::rules::FrameActors::json(&rows)?;
        frame["contacts"]=json!(self.physics.pending_contacts());
        frame["state"]=Value::clone(&self.state);
        Ok(frame)
    }
    /// The frame with its actors apart, and how many actors can receive one. The frame holds an
    /// empty object in their place, and no contacts. A call of the SDK takes the state from the
    /// game, so for one it is nothing here.
    fn frame_parts<'a>(&'a self,stage:&'a Stage,tick:u32,seed:u32,previous:&BTreeMap<String,i16>,previous_xr:Option<&xr::XrState>)->Result<(Value,rows::Rows<'a>,usize)>{
        let mut shown=vec![];
        let sdk_managed=stage.plan.is_some();
        let mut receiving=0;
        let mut poses=crate::shared::Along::new(&self.poses);
        let mut members=self.sdk.as_ref().map(|s|crate::shared::Along::new(&s.members));
        let mut bodies=self.physics.bodies().peekable();
        for (key,spec) in stage.actors.recipients(){
            if poses.get(key).is_none(){continue}
            if members.as_mut().is_some_and(|m|m.get(key).is_none()){continue}
            if spec.receive.is_none(){
                while bodies.next_if(|(id,..)|*id<key.as_str()).is_some(){}
                if bodies.peek().is_some_and(|(id,b,_)|id==key&&b.kind==BodyKind::Static){continue}
            }
            receiving+=1;
            if sdk_managed||stage.actor_view.as_ref().is_some_and(|v|!v.includes(key)){continue}
            shown.push((key,spec));
        }
        let rows=rows::Rows::new(self,stage,&shown)?;
        let mut held=serde_json::Map::new();let mut pressed=serde_json::Map::new();let mut released=serde_json::Map::new();
        for (key,v) in &self.controls{
            held.insert(key.clone(),json!(*v as f64/1000.));
            if *v!=0&&previous.get(key).copied().unwrap_or(0)==0{pressed.insert(key.clone(),json!(true));}
        }
        // While a sequence holds the controls back, they come up once, in its first tick.
        let hidden=self.input_held(tick);
        for (key,v) in previous.iter().filter(|_|hidden!=Some(false)){
            if *v!=0&&self.controls.get(key).copied().unwrap_or(0)==0{released.insert(key.clone(),json!(true));}
        }
        xr::merge_actions(self.xr.as_ref().filter(|_|hidden.is_none()),previous_xr.filter(|_|hidden!=Some(false)),&mut held,&mut pressed,&mut released);
        let recv_limit=stage.budgets.simulation.receiving_actors;
        if receiving>recv_limit{
            return Err(format!("simulation.receivingActors budget exceeded: observed {receiving} active actors, limit {recv_limit} (filter layers, disable Driver.receive, or raise game.budgets.simulation.receivingActors)"))
        }
        let mut frame=json!({"tick":tick,"seed":seed,"dt":1./60.,"noise":mix(seed^tick)as f64/4294967296.,
            "contacts":[],"hits":null,"state":null,"input":held,"pressed":pressed,"released":released});
        if !self.seat_controls.is_empty(){frame["seatInputs"]=crate::network_view::seat_inputs_json(&self.seat_controls)}
        if !self.subtick.is_empty(){frame["subtick"]=crate::network_view::subtick_json(&self.subtick)}
        if let Some(xr)=&self.xr{frame["xr"]=xr.frame_json(previous_xr);}
        frame["hits"]=self.hits.clone();
        if !sdk_managed{frame["state"]=Value::clone(&self.state);}
        frame["actors"]=json!({});
        // Behaviors read joints too, whatever the world script leaves out.
        let wanted=match &stage.plan{
            Some(plan)=>!plan.config.behaviors.is_empty()||plan.config.actor_view.as_ref().is_none_or(|v|v.joints()),
            None=>stage.actor_view.as_ref().is_none_or(|v|v.joints()),
        };
        let joints=if wanted{self.physics.named_joints()}else{Default::default()};
        if !joints.is_empty(){frame["joints"]=json!(joints)}
        let broken=self.physics.broken_joints();
        if !broken.is_empty(){frame["jointBreaks"]=json!(broken)}
        if !self.sounds.is_empty(){frame["soundCursors"]=self.sounds.snapshot()}
        let bank=stage.sound_bank.as_ref().map_err(Clone::clone)?;
        if bank.has_parameters(){frame["soundParameters"]=self.sound_timeline.parameters(bank,tick)}
        if let Some(level)=self.level_view(stage){frame["level"]=level}
        if let (Some(npc),Some(plan))=(&self.npc,&stage.npc){frame["npc"]=npc.frame_with(plan,self,stage)?;}
        frame["weather"]=json!(self.weather(stage));
        if let Some(view)=self.sequence_view(stage,tick){frame["sequenceState"]=view}
        Ok((frame,rows,receiving))
    }
    pub(crate) fn edit_actor(&mut self,id:&str,v:Value)->Result<()>{
        let mut c:Change=serde_json::from_value(v).map_err(|e|e.to_string())?;
        c.snap=true;
        self.apply(id,c)
    }
    /// Evaluate a linked actor's animated bones without its ragdoll overlay,
    /// so active ragdoll motor springs track the pure animated pose.
    fn animated_ragdoll_bones(&mut self,model:&crate::physics::animated::Model,actor:&str,tick:u32)->Result<Vec<physics::ragdoll::BonePose>>{
        let saved=self.poses.get_mut(actor).and_then(|p|p.animation.as_mut()).and_then(|a|a.ragdoll.take());
        let result=model.bones(|id|self.poses.get(id),tick);
        if let Some(r)=saved && let Some(a)=self.poses.get_mut(actor).and_then(|p|p.animation.as_mut()){
            a.ragdoll=Some(r);
        }
        result
    }
    fn has_active_drive_springs(&self,link:&physics::ragdoll::Link)->bool{
        link.parts.iter().any(|p|{
            let found=p.joint.as_deref()
                .and_then(|name|self.physics.config().joints.iter().find(|j|j.id.as_deref()==Some(name)))
                .or_else(||self.physics.config().joints.iter().find(|j|j.a==p.body&&link.parts.iter().any(|o|o.body==j.b)));
            found.is_some_and(|j|matches!(j.kind,
                physics::JointKind::Hinge{spring:Some(s),..}|physics::JointKind::ConeTwist{spring:Some(s),..} if s.stiffness>0.))
        })
    }
    /// Switch each linked ragdoll's bodies on when its actor's animation starts
    /// a ragdoll and off when it lets go. See physics::ragdoll::Link. A bound
    /// model starts the bodies on its animated bones, moving as they moved
    /// since the last tick, and an unbound one from the rest pose. Active
    /// ragdolls with a `drive` profile pull their joints toward the animated pose.
    fn switch_ragdolls(&mut self,stage:&Stage,tick:u32,locks:&crate::Locks)->Result<()>{
        let models=stage.ragdoll_models.as_ref().map_err(Clone::clone)?;
        for link in self.physics.config().ragdolls.clone(){
            if locks.actors.contains(&link.actor){continue}
            let (at,turn,unit,simulated,drive,need_regions)={
                let pose=self.poses.get(&link.actor).ok_or_else(||format!("ragdolls.{}: unknown actor",link.actor))?;
                let r=pose.animation.as_ref().and_then(|a|a.ragdoll.as_deref());
                let simulated=r.is_some_and(|r|r.phase==crate::visual::ragdoll::Phase::Simulated);
                let drive=r.and_then(|r|r.drive.clone()).filter(crate::visual::ragdoll::DriveProfile::is_active);
                let need_regions=r.is_some_and(|r|r.node_regions.is_empty()&&!r.weights.is_default());
                (pose.translation,pose.rotation,pose.scale.iter().all(|s|(s-1.).abs()<=0.001),simulated,drive,need_regions)
            };
            if need_regions && let Some(r)=self.poses.get_mut(&link.actor).and_then(|p|p.animation.as_mut()).and_then(|a|a.ragdoll.as_deref_mut()){
                r.node_regions=link.node_regions();
            }
            let live=link.live(&self.physics)?;
            match(simulated,live){
                (true,false)=>{
                    if !unit{return Err(format!("ragdolls.{}: a ragdoll actor needs unit scale",link.actor))}
                    let started=if let Some(model)=models.get(&link.actor){
                        let now=self.animated_ragdoll_bones(model,&link.actor,tick)?;
                        let before=model.bones(|id|self.previous.get(id),tick.saturating_sub(1))?;
                        link.enter(&mut self.physics,&now,&before)
                    }else{
                        let velocity=self.physics.pose(&link.actor).map_or([0.;3],|b|b.velocity);
                        link.start(&mut self.physics,at,turn,velocity)
                    };
                    started.map_err(|e|format!("ragdolls.{}: {e}",link.actor))?;
                }
                (false,true)=>{
                    if self.has_active_drive_springs(&link){
                        link.drive(&mut self.physics,None).map_err(|e|format!("ragdolls.{}: {e}",link.actor))?;
                    }
                    link.stop(&mut self.physics).map_err(|e|format!("ragdolls.{}: {e}",link.actor))?;
                }
                _=>{}
            }
            if simulated && link.live(&self.physics)?{
                if let Some(profile)=drive{
                    let target=if let Some(model)=models.get(&link.actor){
                        self.animated_ragdoll_bones(model,&link.actor,tick)?
                    }else{
                        link.rest_bone_poses(at,turn)?
                    };
                    link.drive(&mut self.physics,Some((&target,&profile))).map_err(|e|format!("ragdolls.{}: {e}",link.actor))?;
                }else if self.has_active_drive_springs(&link){
                    link.drive(&mut self.physics,None).map_err(|e|format!("ragdolls.{}: {e}",link.actor))?;
                }
            }
        }
        Ok(())
    }
    /// Evaluate declarative `impactTrigger` rules against deterministic contact
    /// impulses from this physics tick, auto-entering ragdoll and emitting
    /// `ragdoll.impact` events.
    fn check_ragdoll_impacts(&mut self,stage:&Stage,tick:u32,locks:&crate::Locks,step:&mut Step)->Result<()>{
        if self.physics.events().is_empty()||locks.has("animation"){return Ok(())}
        let armed:Vec<(String,crate::visual::ragdoll::ImpactTrigger)>=self.poses.iter()
            .filter(|(id,_)|!locks.actors.contains(*id))
            .filter_map(|(id,pose)|{
                let r=pose.animation.as_ref()?.ragdoll.as_deref()?;
                if r.phase==crate::visual::ragdoll::Phase::Simulated{return None}
                Some((id.clone(),r.impact_trigger.clone()?))
            }).collect();
        if armed.is_empty(){return Ok(())}
        let models=stage.ragdoll_models.as_ref().map_err(Clone::clone)?;
        let links=self.physics.config().ragdolls.clone();
        let events=self.physics.events().to_vec();
        for (actor_id,trigger) in armed{
            let link=links.iter().find(|l|l.actor==actor_id);
            let (at,turn,unit)={
                let pose=&self.poses[&actor_id];
                (pose.translation,pose.rotation,pose.scale.iter().all(|s|(s-1.).abs()<=0.001))
            };
            let animated=if let (Some(_),Some(model))=(link,models.get(&actor_id)){
                Some(self.animated_ragdoll_bones(model,&actor_id,tick)?)
            }else{None};
            let mut best:Option<(f32,usize,Option<usize>,Option<String>,Option<String>,String,[f32;3],[f32;3])>=None;
            for (ei,c) in events.iter().enumerate(){
                if c.sensor||c.phase==ContactPhase::End||c.impulse<trigger.impulse{continue}
                let (mine,other,sign)=if c.a==actor_id||link.is_some_and(|l|l.parts.iter().any(|p|p.body==c.a)){
                    (&c.a,&c.b,1.0f32)
                }else if c.b==actor_id||link.is_some_and(|l|l.parts.iter().any(|p|p.body==c.b)){
                    (&c.b,&c.a,-1.0f32)
                }else{continue};
                let (part_idx,node,region)=if let Some(link)=link{
                    let idx=link.hit_part(mine,c.point,animated.as_deref(),at,turn);
                    let node=idx.map(|i|link.parts[i].node.clone());
                    let region=idx.and_then(|i|link.parts[i].region.map(|r|r.label().to_string())
                        .or_else(||crate::visual::ragdoll::guess_region(&link.parts[i].node).map(String::from)));
                    (idx,node,region)
                }else{(None,None,None)};
                if !trigger.matches(node.as_deref(),region.as_deref()){continue}
                let normal=[c.normal[0]*sign,c.normal[1]*sign,c.normal[2]*sign];
                if best.as_ref().is_none_or(|b|c.impulse>b.0){
                    best=Some((c.impulse,ei,part_idx,node,region,other.clone(),c.point,normal));
                }
            }
            let Some((impulse,_,part_idx,node,region,other,point,normal))=best else{continue};
            let record=crate::visual::ragdoll::ImpactRecord{
                tick,impulse,other:other.clone(),node:node.clone(),region:region.clone(),point,normal,
            };
            if let Some(r)=self.poses.get_mut(&actor_id).and_then(|p|p.animation.as_mut()).and_then(|a|a.ragdoll.as_deref_mut()){
                r.trigger_impact(&trigger,record.clone());
                if let Some(link)=link && r.node_regions.is_empty(){
                    r.node_regions=link.node_regions();
                }
            }
            if let Some(link)=link{
                if !unit{return Err(format!("ragdolls.{actor_id}: a ragdoll actor needs unit scale"))}
                if !link.live(&self.physics)?{
                    let started=if let (Some(now),Some(model))=(animated.as_ref(),models.get(&actor_id)){
                        let before=model.bones(|id|self.previous.get(id),tick.saturating_sub(1))?;
                        link.enter(&mut self.physics,now,&before)
                    }else{
                        let velocity=self.physics.pose(&actor_id).map_or([0.;3],|b|b.velocity);
                        link.start(&mut self.physics,at,turn,velocity)
                    };
                    started.map_err(|e|format!("ragdolls.{actor_id}: {e}"))?;
                }
                if trigger.impulse_scale>0. && let Some(pi)=part_idx{
                    let scale=(impulse*trigger.impulse_scale).min(1.0e5);
                    let push=[normal[0]*scale,normal[1]*scale,normal[2]*scale];
                    if push.iter().all(|v|v.is_finite()){
                        let _=self.physics.apply(&link.parts[pi].body,BodyAction::Impulse(push));
                    }
                }
                let drive=self.poses.get(&actor_id).and_then(|p|p.animation.as_ref()).and_then(|a|a.ragdoll.as_deref())
                    .and_then(|r|r.drive.clone()).filter(crate::visual::ragdoll::DriveProfile::is_active);
                if let Some(profile)=drive{
                    let target=if let Some(now)=animated{now}else{link.rest_bone_poses(at,turn)?};
                    link.drive(&mut self.physics,Some((&target,&profile))).map_err(|e|format!("ragdolls.{actor_id}: {e}"))?;
                }
            }
            step.events.push(Event::new(tick,"ragdoll.impact",&json!({
                "actor":actor_id,"other":record.other,"node":record.node,"region":record.region,
                "impulse":record.impulse,"point":record.point,"normal":record.normal
            }).to_string()));
        }
        Ok(())
    }
    fn apply_in_stage(&mut self,stage:&Stage,id:&str,mut c:Change,snapped:&mut std::collections::BTreeSet<String>)->Result<()>{
        if c.snap{snapped.insert(id.to_string());}
        if !stage.hierarchy.enabled||stage.hierarchy.parent(id).is_none(){
            return self.apply(id,c);
        }
        if c.navigate.is_some(){return Err("navigate requires a held gameplay intent".into())}
        if let Some(patch)=c.take_mass()?{c.actions.insert(0,BodyAction::MassProperties(patch))}
        if let Some(frame)=c.frame.take(){c.actions.insert(0,BodyAction::Frame(frame))}
        let local=self.locals.entry(id.to_string()).or_default();
        if let Some(v)=c.rotation{
            let q=Quat::from_array(v);if !q.is_finite()||q.length_squared()<0.000001{return Err("degenerate quaternion".into())}
            local.rotation=q.normalize().to_array();
        }
        if let Some(v)=c.translation{
            if !v.iter().all(|x|x.is_finite()&&x.abs()<=100_000.){return Err("invalid local translation".into())}
            local.translation=v;
        }
        if let Some(v)=c.scale{
            if !v.iter().all(|x|x.is_finite()&&(0.0001..=1000.).contains(x)){return Err("invalid local scale".into())}
            local.scale=v;
        }
        let pose=self.poses.get_mut(id).ok_or_else(||format!("unknown driver {id}"))?;
        if let Some(v)=c.tint{pose.tint=v}
        apply_visual_material(pose,&c)?;
        if let Some(edits)=c.materials{crate::visual::apply_material_edits(&mut pose.materials,edits)?}
        if let Some(v)=c.light{pose.light.as_mut().ok_or("missing Light component")?.edit(v)?}
        if let Some(v)=c.emitter{pose.emitter.as_mut().ok_or("missing Emitter component")?.edit(v)?}
        pose.animate(c.clip,c.seconds,c.animation.map(|a|*a))?;
        if let Some(v)=c.visible{pose.visible=v}
        #[cfg(not(fault = "section_mask_ignore_write"))]
        if let Some(v)=c.section_mask{pose.section_mask=v}
        if let Some(v)=c.emission{pose.emission=v}
        if let Some(v)=c.opacity{pose.opacity=v}
        pose.validate()?;
        c.actions.extend(c.enabled.map(BodyAction::Enabled));
        c.actions.extend(c.velocity.map(BodyAction::Velocity));
        c.actions.extend(c.angular_velocity.map(BodyAction::AngularVelocity));
        c.actions.extend(c.impulse.map(BodyAction::Impulse));
        c.actions.extend(c.force.map(BodyAction::Force));
        c.actions.extend(c.torque.map(BodyAction::Torque));
        for a in c.actions{self.physics.apply(id,a)?}
        Ok(())
    }
    pub(crate) fn propagate_transforms(&mut self,stage:&Stage,snapped:&std::collections::BTreeSet<String>)->Result<()>{
        if !stage.hierarchy.enabled{return Ok(())}
        let mut eff_snap=snapped.clone();
        for (id,pid) in stage.hierarchy.links(){
            if self.sdk.as_ref().is_some_and(|s|!s.members.contains_key(id)){continue}
            if eff_snap.contains(pid){eff_snap.insert(id.clone());}
            let Some(parent_pose)=self.poses.get(pid).cloned()else{continue};
            let local=self.locals.get(id).cloned().unwrap_or_default();
            let (wt,wq,ws)=compose_world_pose(&parent_pose,&local);
            let is_snap=eff_snap.contains(id);
            let moved={
                let pose=self.poses.get_mut(id).ok_or_else(||format!("missing child pose {id}"))?;
                let changed=pose.translation!=wt||pose.rotation!=wq||pose.scale!=ws;
                pose.translation=wt;
                pose.rotation=wq;
                pose.scale=ws;
                pose.validate()?;
                changed
            };
            if let Some(body)=self.physics.body(id){
                match body.kind{
                    BodyKind::Kinematic=>{
                        if is_snap{
                            self.physics.apply(id,BodyAction::Teleport{translation:wt,rotation:wq})?;
                        }else if moved{
                            self.physics.apply(id,self.physics.lead(id,wt,wq))?;
                        }
                    }
                    BodyKind::Static=>{
                        if is_snap||moved{
                            self.physics.apply(id,BodyAction::Teleport{translation:wt,rotation:wq})?;
                        }
                    }
                    BodyKind::Dynamic=>{
                        if is_snap{
                            self.physics.apply(id,BodyAction::Teleport{translation:wt,rotation:wq})?;
                        }
                    }
                }
            }
            if is_snap{
                if let Some(p)=self.poses.get(id).cloned(){self.previous.insert(id.clone(),p);}
            }
        }
        Ok(())
    }
    pub(crate) fn sync_hierarchy_after_physics(&mut self,stage:&Stage)->Result<()>{
        if !stage.hierarchy.enabled{return Ok(())}
        for (id,pid) in stage.hierarchy.links(){
            if self.sdk.as_ref().is_some_and(|s|!s.members.contains_key(id)){continue}
            let Some(parent_pose)=self.poses.get(pid).cloned()else{continue};
            if self.physics.body(id).is_some_and(|b|b.kind==BodyKind::Dynamic){
                if let Some(pose)=self.poses.get(id){
                    let local=world_to_local_transform(&parent_pose,pose.translation,pose.rotation,pose.scale);
                    self.locals.insert(id.clone(),local);
                }
            }else if let Some(local)=self.locals.get(id).cloned(){
                let (wt,wq,ws)=compose_world_pose(&parent_pose,&local);
                if let Some(pose)=self.poses.get_mut(id){
                    pose.translation=wt;
                    pose.rotation=wq;
                    pose.scale=ws;
                    pose.validate()?;
                }
            }
        }
        Ok(())
    }
    fn apply(&mut self,id:&str,mut c:Change)->Result<()>{
        if c.navigate.is_some(){return Err("navigate requires a held gameplay intent".into())}
        if let Some(patch)=c.take_mass()?{c.actions.insert(0,BodyAction::MassProperties(patch))}
        if let Some(frame)=c.frame.take(){c.actions.insert(0,BodyAction::Frame(frame))}
        let pose=self.poses.get_mut(id).ok_or_else(||format!("unknown driver {id}"))?;
        if let Some(v)=c.rotation{
            let q=Quat::from_array(v);if !q.is_finite()||q.length_squared()<0.000001{return Err("degenerate quaternion".into())}
            pose.rotation=q.normalize().to_array()
        }
        if let Some(v)=c.translation{pose.translation=v}
        if let Some(v)=c.scale{pose.scale=v}
        if let Some(v)=c.tint{pose.tint=v}
        apply_visual_material(pose,&c)?;
        if let Some(edits)=c.materials{crate::visual::apply_material_edits(&mut pose.materials,edits)?}
        if let Some(v)=c.light{pose.light.as_mut().ok_or("missing Light component")?.edit(v)?}
        if let Some(v)=c.emitter{pose.emitter.as_mut().ok_or("missing Emitter component")?.edit(v)?}
        pose.animate(c.clip,c.seconds,c.animation.map(|a|*a))?;
        if let Some(v)=c.visible{pose.visible=v}
        #[cfg(not(fault = "section_mask_ignore_write"))]
        if let Some(v)=c.section_mask{pose.section_mask=v}
        if let Some(v)=c.emission{pose.emission=v}
        if let Some(v)=c.opacity{pose.opacity=v}
        pose.validate()?;
        if let Some(body)=self.physics.body(id){
            let a=match(body.kind,c.translation,c.rotation){
                (BodyKind::Kinematic,Some(_),_)|(BodyKind::Kinematic,_,Some(_)) if !c.snap=>
                    Some(self.physics.lead(id,pose.translation,pose.rotation)),
                (_,Some(_),_)=>Some(BodyAction::Teleport{translation:pose.translation,rotation:pose.rotation}),
                (_,None,Some(_))=>Some(BodyAction::Rotation(pose.rotation)),
                _=>None,
            };
            if let Some(action)=a{self.physics.apply(id,action)?}
        }
        c.actions.extend(c.enabled.map(BodyAction::Enabled));
        c.actions.extend(c.velocity.map(BodyAction::Velocity));
        c.actions.extend(c.angular_velocity.map(BodyAction::AngularVelocity));
        c.actions.extend(c.impulse.map(BodyAction::Impulse));
        c.actions.extend(c.force.map(BodyAction::Force));
        c.actions.extend(c.torque.map(BodyAction::Torque));
        for a in c.actions{self.physics.apply(id,a)?}
        if c.snap{self.previous.insert(id.to_string(),pose.clone());}
        Ok(())
    }
    pub fn material_param(&self,id:&str,default:[f32;4],alpha:f32)->[f32;4]{
        let a=alpha.clamp(0.,1.);
        let cur=self.material_params.get(id).copied().unwrap_or(default);
        if a>=1.{return cur}
        let prev=self.previous_material_params.get(id).copied().unwrap_or(default);
        std::array::from_fn(|k|prev[k]+(cur[k]-prev[k])*a)
    }
    pub fn pass_param(&self,id:&str,default:[f32;4],alpha:f32)->[f32;4]{
        let a=alpha.clamp(0.,1.);
        let cur=self.pass_params.get(id).copied().unwrap_or(default);
        if a>=1.{return cur}
        let prev=self.previous_pass_params.get(id).copied().unwrap_or(default);
        std::array::from_fn(|k|prev[k]+(cur[k]-prev[k])*a)
    }
    pub fn named_material_params(&self,id:&str,master:&crate::materials::MaterialAsset,base_values:&BTreeMap<String,crate::materials::ParamValue>,alpha:f32)->BTreeMap<String,crate::materials::ParamValue>{
        let a=alpha.clamp(0.,1.);
        let cur_map=self.named_material_params.get(id);
        let prev_map=self.previous_named_material_params.get(id);
        let mut out=BTreeMap::new();
        for (pname,spec) in &master.params{
            let fallback=base_values.get(pname).unwrap_or(&spec.default);
            let cur=cur_map.and_then(|m|m.get(pname)).unwrap_or(fallback);
            let val=if a>=1.{
                let mut v=cur.clone();
                v.canonicalize();
                v
            }else{
                let prev=prev_map.and_then(|m|m.get(pname)).unwrap_or(fallback);
                crate::materials::ParamValue::interpolate(prev,cur,spec.kind,a)
            };
            out.insert(pname.clone(),val);
        }
        out
    }
    pub(crate) fn validate_gpu_params(&self)->Result<()>{
        for (kind,limit,map) in [
            ("materials",crate::graphics::MAX_MATERIALS,&self.material_params),
            ("materials",crate::graphics::MAX_MATERIALS,&self.previous_material_params),
            ("passes",crate::graphics::MAX_SCREEN_PASSES,&self.pass_params),
            ("passes",crate::graphics::MAX_SCREEN_PASSES,&self.previous_pass_params),
        ]{
            if map.len()>limit{return Err(format!("{kind}: at most {limit} entries"))}
            for (k,vals) in map{
                if !valid_id(k)||vals.iter().any(|x|!x.is_finite()||x.abs()>1.0e6){
                    return Err(format!("{kind}.{k}: requires a valid ID and four finite parameters within ±1e6"))
                }
            }
        }
        for map in [&self.named_material_params,&self.previous_named_material_params]{
            if map.len()>crate::materials::MAX_MATERIAL_PARAMS_VEC4{
                return Err(format!("materialParams: at most {} material entries",crate::materials::MAX_MATERIAL_PARAMS_VEC4));
            }
            for (mat_id,params) in map{
                if !valid_id(mat_id){
                    return Err(format!("materialParams.{mat_id}: invalid material ID"));
                }
                if params.len()>crate::materials::MAX_PARAMS_PER_MATERIAL{
                    return Err(format!("materialParams.{mat_id}: at most {} parameters",crate::materials::MAX_PARAMS_PER_MATERIAL));
                }
                for (pname,val) in params{
                    if !crate::materials::valid_wgsl_ident(pname){
                        return Err(format!("materialParams.{mat_id}.{pname}: invalid parameter name"));
                    }
                    val.validate_untyped().map_err(|e|format!("materialParams.{mat_id}.{pname}: {e}"))?;
                }
            }
        }
        Ok(())
    }
    fn commit_named_material_params(&mut self,stage:&Stage,edits:BTreeMap<String,BTreeMap<String,Option<crate::materials::ParamValue>>>)->Result<()>{
        self.previous_named_material_params.clone_from(&self.named_material_params);
        if edits.is_empty(){return Ok(())}
        let known=!stage.material_param_specs.is_empty();
        for (mat_id,param_edits) in edits{
            if !valid_id(&mat_id){return Err(format!("materialParams.{mat_id}: invalid material ID"))}
            let specs=if known{
                Some(stage.material_param_specs.get(&mat_id)
                    .ok_or_else(||format!("materialParams.{mat_id}: unknown material or materialInstance"))?)
            }else{None};
            for (pname,opt_val) in param_edits{
                if !crate::materials::valid_wgsl_ident(&pname){
                    return Err(format!("materialParams.{mat_id}.{pname}: invalid parameter name"));
                }
                let spec=match specs{
                    Some(s)=>Some(s.get(&pname).ok_or_else(||format!("materialParams.{mat_id}.{pname}: unknown parameter"))?),
                    None=>None,
                };
                match opt_val{
                    Some(mut val)=>{
                        val.canonicalize();
                        if let Some(spec)=spec{
                            val.validate_as(spec.kind,spec.min,spec.max)
                                .map_err(|e|format!("materialParams.{mat_id}.{pname}: {e}"))?;
                            if spec.kind==crate::materials::ParamKind::Surface
                                && let crate::materials::ParamValue::Text(s)=&val
                                && !s.is_empty()
                                && !stage.material_surface_assets.contains(s)
                            {
                                return Err(format!("materialParams.{mat_id}.{pname}: unknown surface asset {s}"));
                            }
                        }else{
                            val.validate_untyped()
                                .map_err(|e|format!("materialParams.{mat_id}.{pname}: {e}"))?;
                        }
                        let entry=self.named_material_params.entry(mat_id.clone()).or_default();
                        entry.insert(pname,val);
                        if entry.len()>crate::materials::MAX_PARAMS_PER_MATERIAL{
                            return Err(format!("materialParams.{mat_id}: at most {} parameters",crate::materials::MAX_PARAMS_PER_MATERIAL));
                        }
                    }
                    None=>{
                        if let Some(entry)=self.named_material_params.get_mut(&mat_id){
                            entry.remove(&pname);
                            if entry.is_empty(){self.named_material_params.remove(&mat_id);}
                        }
                    }
                }
            }
        }
        if self.named_material_params.len()>crate::materials::MAX_MATERIAL_PARAMS_VEC4{
            return Err(format!("materialParams: at most {} material entries",crate::materials::MAX_MATERIAL_PARAMS_VEC4));
        }
        Ok(())
    }
    fn commit_gpu_params(&mut self,stage:&Stage,materials:BTreeMap<String,Option<[f32;4]>>,passes:BTreeMap<String,Option<[f32;4]>>)->Result<()>{
        self.previous_material_params.clone_from(&self.material_params);
        for (id,val) in materials{
            if !valid_id(&id){return Err(format!("materials.{id}: invalid GPU material ID"))}
            if stage.has_gpu&&!stage.gpu_materials.contains(&id){
                return Err(format!("materials.{id}: unknown GPU material"));
            }
            match val{
                Some(vals)=>{
                    if vals.iter().any(|x|!x.is_finite()||x.abs()>1.0e6){
                        return Err(format!("materials.{id}: parameters must be finite within ±1e6"));
                    }
                    self.material_params.insert(id,vals);
                }
                None=>{self.material_params.remove(&id);}
            }
        }
        if self.material_params.len()>crate::graphics::MAX_MATERIALS{
            return Err(format!("materials: at most {} GPU material entries",crate::graphics::MAX_MATERIALS));
        }
        self.previous_pass_params.clone_from(&self.pass_params);
        for (id,val) in passes{
            if !valid_id(&id){return Err(format!("passes.{id}: invalid GPU pass ID"))}
            if stage.has_gpu&&!stage.gpu_passes.contains(&id){
                return Err(format!("passes.{id}: unknown GPU pass"));
            }
            match val{
                Some(vals)=>{
                    if vals.iter().any(|x|!x.is_finite()||x.abs()>1.0e6){
                        return Err(format!("passes.{id}: parameters must be finite within ±1e6"));
                    }
                    self.pass_params.insert(id,vals);
                }
                None=>{self.pass_params.remove(&id);}
            }
        }
        if self.pass_params.len()>crate::graphics::MAX_SCREEN_PASSES{
            return Err(format!("passes: at most {} GPU pass entries",crate::graphics::MAX_SCREEN_PASSES));
        }
        Ok(())
    }
    fn commit_render_targets(&mut self,edits:BTreeMap<String,RenderTargetChange>,locked:bool)->Result<()>{
        if self.render_targets.is_empty()&&edits.is_empty(){
            self.previous_render_targets.clear();
            return Ok(());
        }
        let mut staged=Vec::with_capacity(edits.len());
        for (id,change) in edits{
            let mut next=self.render_targets.get(&id)
                .ok_or_else(||format!("renderTargets.{id}: unknown RenderTarget entity"))?
                .clone();
            next.cut=false;
            if let Some(v)=change.active{next.active=v}
            if let Some(v)=change.eye{next.eye=v}
            if let Some(v)=change.target{next.target=v}
            if let Some(v)=change.fov{next.fov=v}
            if let Some(v)=change.roll{next.roll=v}
            if let Some(v)=change.cut{next.cut=v}
            if let Some(v)=change.near_meters{next.near_meters=Some(v)}
            if let Some(v)=change.far_meters{next.far_meters=Some(v)}
            if let Some(v)=change.exposure{next.exposure=v}
            if let Some(v)=change.every{next.every=v}
            if change.refresh{next.refresh_serial=next.refresh_serial.wrapping_add(1)}
            next.validate().map_err(|e|format!("renderTargets.{id}: {e}"))?;
            staged.push((id,next));
        }
        self.previous_render_targets.clone_from(&self.render_targets);
        for rt in self.render_targets.values_mut(){rt.cut=false}
        if !locked{
            for (id,next) in staged{
                self.render_targets.insert(id,next);
            }
        }
        Ok(())
    }
    /// Interpolated render-to-texture cameras for a display frame `alpha` of the
    /// way from the previous tick.
    pub fn render_targets(&self,alpha:f32)->BTreeMap<String,RenderTargetState>{self.render_targets_across(alpha,None)}
    /// With `moved` as in `seat_views_across`.
    pub fn render_targets_across(&self,alpha:f32,moved:Option<&Cuts>)->BTreeMap<String,RenderTargetState>{
        let alpha=alpha.clamp(0.,1.);
        let cuts=self.cuts(moved).targets;
        self.render_targets.iter().map(|(id,cur)|{
            let state=match self.previous_render_targets.get(id){
                Some(prev)=>RenderTargetState{cut:cuts.contains(id),..cur.clone()}.interpolated(prev,alpha),
                None=>RenderTargetState{cut:true,..cur.clone()},
            };
            (id.clone(),state)
        }).collect()
    }
    /// A sound packet as an event. Its place counts from where a streamed level opened, so a sound
    /// that plays while the frame moves stays where it is.
    fn sound_event(&self,stage:&Stage,tick:u32,mut packet:Value)->Event{
        let moved=||crate::levels::stream::moved(&stage.level.as_ref()?.stream.as_ref()?.world,self.level.as_ref()?);
        crate::audio::carry(&mut packet,moved().unwrap_or_default().map(|v|-v));
        Event::new(tick,"audio",&packet.to_string())
    }
    fn record_effects(&mut self,stage:&Stage,step:&mut Step,tick:u32,seed:u32,changes:&mut Changes)->Result<()>{
        let locked=self.locks.as_ref().is_some_and(|locks|locks.has("audio"));
        for value in self.sound_timeline.tick(stage,&mut self.sounds,tick,seed,locked,std::mem::take(&mut changes.sounds))?{
            step.events.push(self.sound_event(stage,tick,value));
        }
        for signal in changes.events.drain(..){
            if !valid_id(&signal.kind){return Err("invalid game event".into())}
            step.events.push(Event::new(tick,&format!("game.{}",signal.kind),&signal.detail.to_string()));
        }
        haptics::emit(std::mem::take(&mut changes.rumble),step,tick)?;
        Ok(())
    }
}
pub const MAX_UI_EVENTS:usize=2048;
pub const MAX_UI_EVENTS_BYTES:usize=1024*1024;
pub fn controls(input:&Value)->Result<BTreeMap<String,i16>>{
    crate::network_view::parse_controls(input).map(|p|p.flat)
}
impl State{
    /// See `SimPlugin::refresh`.
    pub(crate) fn refresh_plugins(&mut self,nav:&Navigation)->Result<()>{
        let (Some(game),Some(stage))=(&mut self.play,nav.stage.as_deref()) else{return Ok(())};
        game.refresh_plugins(stage)
    }
    pub(crate) fn script_tick(&mut self,mut game:Arcade,commands:&[Command],nav:&Navigation,rules:&mut impl OrderPolicy,temp:&mut Scratch,live:bool)->Result<Step>{
        // A private write set contains all effects, including contacts. On any
        // script or validation error the publicly observable state stays put.
        let stage=nav.stage.as_deref().ok_or("no scripted stage")?;
        let tick=self.tick+1;
        let mut held=game.controls.clone();
        let prev_xr=game.xr;
        game.subtick.clear();
        let mut step=Step::default();
        let mut fired_triggers=Vec::new();
        let (mut held_seats,mut voters)=(None,None);
        for cmd in commands{
            let accepted=cmd.seat==self.player&&cmd.action==Action::Input;
            let reason=if cmd.seat!=self.player{"foreign"}else if !accepted{"invalid_action"}else{"accept"};
            if accepted{
                let parsed=crate::network_view::parse_controls(&cmd.input)?;
                let params_only=cmd.input.as_object().is_some_and(|o|!o.is_empty()&&o.keys().all(|k|matches!(k.as_str(),"params"|"triggers")||o[k].is_object()&&k==PROGRESS||o[k].is_array()&&k==crate::network_view::VOTERS));
                if !params_only{
                    game.controls=parsed.flat;
                    if parsed.version==crate::network_view::INPUT_RECORD_V2{
                        let old=std::mem::replace(&mut game.seat_controls,parsed.by_seat);
                        held_seats.get_or_insert(old);
                    }
                }
                if parsed.voters.is_some(){voters=parsed.voters}
                if !parsed.subtick.is_empty(){
                    game.subtick.extend(parsed.subtick);
                }
                if let Some(xr_val)=cmd.input.get("xr"){game.xr=xr::parse_opt(xr_val)?;}
                if let Some(map)=cmd.input.get("params").and_then(Value::as_object){
                    for (k,v) in map{game.params.set(&stage.param_specs,k,v,crate::params::ParamSource::Host,tick)?;}
                }
                if let Some(list)=cmd.input.get("triggers").and_then(Value::as_array){
                    for item in list{
                        if fired_triggers.len()>=crate::params::MAX_TRIGGERS_PER_TICK{return Err("trigger budget exceeded".into())}
                        let (name,detail)=crate::params::parse_trigger_item(item)?;
                        let fired=game.params.fire(&stage.trigger_specs,name,detail,crate::params::ParamSource::Host,tick)?;
                        step.events.push(Event::new(tick,&format!("trigger.{}",fired.name),&json!({"source":fired.source,"count":fired.count,"detail":fired.detail}).to_string()));
                        fired_triggers.push(fired);
                    }
                }
            }
            step.receipts.push(Receipt{tick,id:cmd.id.clone(),accepted,reason:reason.to_string()});
        }
        if !game.locks.as_ref().is_some_and(|v|v.has("weather")) { game.advance_weather(); }
        for event in game.sounds.advance(tick,game.locks.as_ref().is_some_and(|v|v.has("audio")))?{
            step.events.push(game.sound_event(stage,tick,event));
        }
        let mut due=game.advance_cutscene(stage,tick,cutscene::Before{flat:&held,seats:held_seats,xr:prev_xr.as_ref(),voters},&mut step)?;
        let players=due.holds.then(||game.hold_input());
        if let Some(key)=&due.spent{game.spend(key,&mut held)}
        temp.mark(crate::sdk::Cut::Inputs);
        game.sense_npc(stage,tick)?;
        temp.mark(crate::sdk::Cut::Perception);
        let (mut view,rows,receiving)=game.frame_parts(stage,tick,self.seed,&held,prev_xr.as_ref())?;
        view["seat"]=json!(self.player);
        // A headset's buttons are not among the controls.
        if let Some(key)=&due.spent && let Some(pressed)=view["pressed"].as_object_mut(){pressed.remove(key);}
        let messages=commands.iter().filter(|c|c.action==Action::Input&&c.seat==self.player)
          .filter_map(|c|c.input["uiEvents"].as_array()).flatten().collect::<Vec<_>>();
        if !messages.is_empty(){
            if messages.len()>MAX_UI_EVENTS{return Err("UI event budget exceeded".into())}
            view["uiEvents"]=json!(messages);
        }
        if let Some(cmd)=commands.iter().rfind(|c|c.action==Action::Input&&c.seat==self.player&&hands_progress(&c.input)){
            view[PROGRESS]=cmd.input[PROGRESS].clone();
        }
        if !game.params.values.is_empty(){view["params"]=game.params.to_frame_json();}
        if !fired_triggers.is_empty()||!due.triggers.is_empty(){
            view["triggers"]=json!(fired_triggers.iter().chain(&due.triggers).collect::<Vec<_>>());
        }
        if !due.events.is_empty(){view["sequenceEvents"]=Value::Array(std::mem::take(&mut due.events));}
        temp.measure(1);
        let locks=game.locks.clone().unwrap_or_default();
        let vm_scale=stage.budgets.simulation.vm_scale();
        let mut prepared=BTreeMap::new();
        let answer=if locks.has("scripts"){drop(rows);Ok(Changes::default())}else if stage.plan.is_some(){
            drop(rows);
            // Behaviors get those of their actors apart from this.
            if stage.plan.as_ref().and_then(|p|p.config.actor_view.as_ref()).is_none_or(|v|v.contacts()){view["contacts"]=json!(game.physics.pending_contacts());}
            Err(crate::sdk::dispatch(&mut game,view,nav,tick,self.seed,rules,temp,&mut step,false,live.then_some(&mut prepared))?)
        }else{
            let changes=rules.step_with_actors(view,&rows,vm_scale,Changes::from_json)?;
            drop(rows);
            Ok(changes)
        };
        game.telemetry.record_receiving(receiving);
        temp.measure(2);
        if locks.has("physics")&&!locks.has("scripts"){
            game.physics.consume_paused_contacts();
        }
        let mut changes=answer.or_else(Changes::from_json)?;
        if !prepared.is_empty(){
            debug_assert!(changes.actors.is_empty());
            changes.actors=prepared;
        }
        for (k,v) in std::mem::take(&mut changes.params){
            if game.sequence_owns(stage,tick,&k){continue}
            game.params.set(&stage.param_specs,&k,&v,crate::params::ParamSource::Script,tick)?;
        }
        if fired_triggers.len()+changes.triggers.len()>crate::params::MAX_TRIGGERS_PER_TICK{
            return Err("trigger budget exceeded".into());
        }
        for item in std::mem::take(&mut changes.triggers){
            let (name,detail)=crate::params::parse_trigger_item(&item)?;
            let fired=game.params.fire(&stage.trigger_specs,name,detail,crate::params::ParamSource::Script,tick)?;
            step.events.push(Event::new(tick,&format!("trigger.{}",fired.name),&json!({"source":fired.source,"count":fired.count,"detail":fired.detail}).to_string()));
        }
        if let Some(state)=changes.state.take(){
            crate::state_size::check_for_budgets("state",&state,64,&stage.budgets)?;
            game.state=state.into();
        }
        if let Some(value)=changes.progress.take(){step.progress=Some(crate::progress::returned(value,&stage.budgets)?);}
        if let Some(ui)=changes.ui.take(){
            if !ui.is_object(){return Err("ui must be an object".into())}
            if !stage.budgets.simulation.is_unconstrained(){
                let kib=32usize.saturating_mul(stage.budgets.simulation.vm_scale() as usize);
                if ui.to_string().len()>kib.saturating_mul(1024){return Err(format!("ui must be an object up to {kib} KiB"))}
            }
            game.ui=ui;
        }
        // Immediate mode: each step replaces the set. Stored as returned and never read here.
        game.debug.set(changes.debug.take());
        game.previous_camera.clone_from(&game.camera);
        let covered=!locks.has("camera")&&game.uncover();
        game.camera.cut=false;
        if let Some(cam)=changes.camera.take(){cam.validate()?;if !locks.has("camera"){game.camera=cam;}}
        game.commit_views(changes.views.take(),locks.has("camera"))?;
        game.commit_render_targets(std::mem::take(&mut changes.render_targets),locks.has("camera"))?;
        if !locks.has("camera"){game.cover(stage,tick,covered,&due)}
        // A weather lock holds both the current value and any active blend.
        // Explicit run.intervene patches still use the checked setter directly.
        if let Some(w)=changes.weather.take() && !locks.has("weather"){game.set_weather(stage,w)?;}
        if !locks.has("weather"){game.light_cutscene(stage,&due)?}
        changes.sounds.splice(..0,std::mem::take(&mut due.sounds));
        if let Some(order)=changes.sequence.take(){game.request_cutscene(stage,tick,order)?}
        if locks.has("audio"){changes.sounds.clear()}
        game.commit_npc(stage,changes.npc.take())?;
        game.commit_gpu_params(stage,std::mem::take(&mut changes.materials),std::mem::take(&mut changes.passes))?;
        game.commit_named_material_params(stage,std::mem::take(&mut changes.material_params))?;
        game.decals.expire(tick);
        if let Some(dc)=changes.decals.take(){
            let poses=&game.poses;
            game.decals.apply(dc,tick,|id|poses.contains_key(id))?;
        }
        if let Some(bc)=changes.bends.take(){
            let poses=&game.poses;
            game.bends.apply(bc,|id|poses.contains_key(id))?;
        }
        game.record_effects(stage,&mut step,tick,self.seed,&mut changes)?;
        temp.mark(crate::sdk::Cut::Changes);
        for batch in std::mem::take(&mut changes.actor_batches){
            let n=batch.ids.len();
            if batch.translations.as_ref().is_some_and(|v|v.len()!=n)
                || batch.rotations.as_ref().is_some_and(|v|v.len()!=n)
                || batch.scales.as_ref().is_some_and(|v|v.len()!=n)
                || batch.visibles.as_ref().is_some_and(|v|v.len()!=n)
                || batch.section_masks.as_ref().is_some_and(|v|v.len()!=n)
            {
                return Err(format!("actorBatches arrays must match ids length ({n})"));
            }
            for (i,id) in batch.ids.into_iter().enumerate(){
                let entry=changes.actors.entry(id).or_default();
                if let Some(v)=&batch.translations{entry.translation=Some(v[i]);}
                if let Some(v)=&batch.rotations{entry.rotation=Some(v[i]);}
                if let Some(v)=&batch.scales{entry.scale=Some(v[i]);}
                if let Some(v)=&batch.visibles{entry.visible=Some(v[i]);}
                if let Some(v)=&batch.section_masks{entry.section_mask=Some(v[i]);}
                entry.snap|=batch.snap;
            }
        }
        let unconstrained=stage.budgets.simulation.is_unconstrained();
        let scale=stage.budgets.simulation.vm_scale() as usize;
        let query_limit=if unconstrained{crate::budgets::SAFE_MAX_COUNT}else{64usize.saturating_mul(scale)};
        let change_limit=stage.budgets.simulation.actor_changes;
        if changes.queries.len()>query_limit{
            return Err(format!("simulation.queries budget exceeded: observed {}, limit {query_limit}",changes.queries.len()))
        }
        if changes.actors.len()>change_limit{
            return Err(format!("simulation.actorChanges budget exceeded: observed {} distinct actors, limit {change_limit} (raise game.budgets.simulation.actorChanges)",changes.actors.len()))
        }
        game.move_cutscene(&mut due,&mut changes.actors);
        game.telemetry.record_changes(changes.actors.len());
        let joint_limit=if unconstrained{crate::budgets::SAFE_MAX_COUNT}else{256usize.saturating_mul(scale)};
        if changes.joints.len()>joint_limit{return Err(format!("tick budget is {joint_limit} joint changes"))}
        let hit_limit=if unconstrained{crate::budgets::SAFE_MAX_COUNT}else{512usize.saturating_mul(scale)};
        let mut hits=serde_json::Map::new();
        let mut results=0;
        let cache=crate::physics::FrameQueries::default();
        cache.expect(changes.queries.len());
        let pose_cache=crate::physics::animated::PoseCache::default();
        let pose_tick=tick.saturating_sub(1);
        #[derive(Deserialize)]
        #[serde(tag="type",rename_all="camelCase",deny_unknown_fields)]
        enum PoseQuery{
            Bone{actor:String,bone:String},
            HitRegions{actor:String},
        }
        for(key,query)in changes.queries{
            if !valid_id(&key){return Err("query needs a stable key".into())}
            let value=if matches!(query["type"].as_str(),Some("route"|"routeCheck")){
                results+=1;
                game.request_navigation(stage,tick,&query)?
            }else if query["type"]=="spots"{
                let report=game.evaluate_spots(stage,&query)?;
                results+=report["returned"].as_u64().unwrap_or(1) as usize;
                report
            }else if query["type"]=="water"{
                let sample=crate::plugin::services::query_water_request(stage,tick,&query,game.native_water_field(stage))?;
                results+=usize::from(!sample.is_null());
                sample
            }else if matches!(query["type"].as_str(),Some("bone"|"hitRegions")){
                match serde_json::from_value::<PoseQuery>(query).map_err(|e|format!("queries.{key}: {e}"))?{
                    PoseQuery::Bone{actor,bone}=>{
                        let sample=physics::animated::query_bone(stage,&game.physics,&game.poses,pose_tick,&pose_cache,&actor,&bone)
                            .map_err(|e|format!("queries.{key}: {e}"))?;
                        results+=usize::from(sample.is_some());
                        json!(sample)
                    }
                    PoseQuery::HitRegions{actor}=>{
                        let list=physics::animated::query_hit_regions(stage,&game.physics,&game.poses,pose_tick,&pose_cache,&actor)
                            .map_err(|e|format!("queries.{key}: {e}"))?;
                        results+=list.len();
                        json!(list)
                    }
                }
            }else{
                let query:PhysicsQuery=serde_json::from_value(query).map_err(|e|format!("queries.{key}: {e}"))?;
                let list=physics::animated::query_physics_at(stage,&game.physics,&game.poses,Some(&game.previous),pose_tick,&cache,&pose_cache,&query)
                    .map_err(|e|format!("queries.{key}: {e}"))?;
                results+=list.len();json!(list)
            };
            if results>hit_limit{return Err(format!("more than {hit_limit} hits in a single tick"))}
            hits.insert(key,value);
        }
        game.hits=Value::Object(hits);
        temp.mark(crate::sdk::Cut::Queries);
        game.previous.follow(&game.poses);
        game.joint_layers.advance(&locks);
        if game.locks.is_none(){
            game.poses.edit_values(Presentation::advance_animation);
        }else if !locks.has("animation"){
            for (id,pose) in &mut game.poses{if !locks.actors.contains(id){pose.advance_animation();}}
        }
        temp.mark(crate::sdk::Cut::Poses);
        if !locks.has("physics")&&(game.navigation.is_some()||changes.actors.values().any(|a|a.navigate.is_some())){
            let mut goals=BTreeMap::new();
            for(id,c)in &mut changes.actors{
                if locks.actors.contains(id){continue}
                if let Some(goal)=c.navigate.take(){
                    if c.translation.is_some()||c.velocity.is_some()||c.angular_velocity.is_some()||c.enabled.is_some()||!c.actions.is_empty(){
                        return Err(format!("actors.{id}: navigate conflicts with physical movement intents"))
                    }
                    goals.insert(id.clone(),goal);
                }
            }
            for(id,motion)in game.navigate(stage,tick,&goals)?{
                changes.actors.get_mut(&id).unwrap().actions.push(BodyAction::MoveAndSlide(motion));
            }
        }
        temp.mark(crate::sdk::Cut::Navigation);
        let mut snapped=std::collections::BTreeSet::new();
        for(id,mut change)in changes.actors{
            if locks.actors.contains(&id)||locks.has("physics")&&game.physics.body(&id).is_some(){continue}
            if locks.has("animation"){change.animation=None;change.clip=None;change.seconds=None;}
            if change.animation.as_ref().and_then(|a|a.locomotion.as_ref()).is_some_and(|q|q.enabled){
                stage.timelines.require_locomotion(&id)?;
            }
            game.start_flight(&id,tick,&mut change).map_err(|e|format!("actors.{id}: {e}"))?;
            game.apply_in_stage(stage,&id,change,&mut snapped).map_err(|e|format!("actors.{id}: {e}"))?;
        }
        game.fly(stage,tick,&locks)?;
        game.propagate_transforms(stage,&snapped)?;
        game.pose_cutscene(&mut due,&locks);
        game.cut_actors(&due);
        if !locks.has("physics"){
            for(id,edit)in std::mem::take(&mut changes.joints){game.physics.apply_joint_edit(&id,&edit).map_err(|e|format!("joints.{id}: {e}"))?;}
            if !game.physics.config().ragdolls.is_empty(){game.switch_ragdolls(stage,tick,&locks)?;}
        }
        temp.measure(3);
        if !game.native_states.is_empty()&&!locks.has("physics"){
            game.run_native_phase(stage,tick,self.seed,crate::plugin::NativePhase::PrePhysics)?;
        }
        if !locks.has("physics"){game.telemetry.bodies_at_edge.clear()}
        if !game.physics.is_empty()&&!locks.has("physics"){
            game.step_bodies(stage,tick,&locks)?;
            let mut targets=game.poses.iter_mut().peekable();
            for(id,def,body)in game.physics.bodies(){
                if physics::at_edge(&body.translation)&&def.kind!=BodyKind::Static{game.telemetry.bodies_at_edge.push(id.to_owned())}
                while targets.next_if(|(key,_)|key.as_str()<id).is_some(){}
                let Some((_,target))=targets.next_if(|(key,_)|*key==id)else{
                    if game.physics.cell_owner(id).is_some()||game.physics.piece_owner(id).is_some(){continue}
                    return Err("missing actor in physics step".into())
                };
                target.translation=body.translation;
                target.rotation=body.rotation;
            }
            game.sync_hierarchy_after_physics(stage)?;
            game.check_ragdoll_impacts(stage,tick,&locks,&mut step)?;
            if !game.physics.config().ragdolls.is_empty(){
                crate::visual::ragdoll::supply(&mut game.poses,&physics::ragdoll::Bones(&game.physics),&locks)?;
            }
            for c in game.physics.events().iter().filter(|c| c.phase!=ContactPhase::Stay){
                let kind=match (c.sensor,c.phase){
                    (true,ContactPhase::Begin)=>"trigger.begin",(true,_)=>"trigger.end",
                    (false,ContactPhase::Begin)=>"contact.begin",(false,_)=>"contact.end",
                };
                step.events.push(Event::new(tick,kind,&json!([&c.a,&c.b]).to_string()))
            }
            for brk in game.physics.broken_joints(){
                step.events.push(Event::new(tick,"joint.break",&json!(brk).to_string()));
            }
        }
        temp.mark(crate::sdk::Cut::Physics);
        if !locks.has("animation"){
            stage.timelines.locomote(&mut game,&stage.terrain,tick,&locks)?;
            if !game.native_states.is_empty(){
                game.run_native_phase(stage,tick,self.seed,crate::plugin::NativePhase::Animation)?;
            }
        }
        if !game.native_states.is_empty()&&!locks.has("physics"){
            game.run_native_phase(stage,tick,self.seed,crate::plugin::NativePhase::PostPhysics)?;
        }
        if !locks.has("camera"){game.aim(stage,tick,&due)}
        // Streaming can shift the frame or release actors. Record before that
        // happens. Elsewhere the final poses still apply at commit.
        let prior_trails=self.play.as_mut()
            .filter(|_|!game.emitter_trails.is_empty()&&stage.level.as_ref().is_none_or(|s|s.cells.is_none()))
            .map(|old|&mut old.emitter_trails);
        if prior_trails.is_none(){game.record_emitter_trails(stage,tick);}
        game.advance_bends();
        let (total,active,sleeping,static_b)=game.physics.body_counts();
        game.telemetry.record_physics(total,active,sleeping,static_b);
        temp.measure(4);
        if let Some(directive)=changes.level{
            if changes.finish.is_some(){return Err("a tick cannot finish and request a level".into())}
            game.request_level(stage,&mut step,tick,self.limit,directive)?;
        }
        game.advance_cells(stage,tick,&changes.distant,&mut step)?;
        if game.level.as_ref().is_some_and(|v|v.entered==tick&&!v.cells.as_ref().is_some_and(|s|s.continuous_camera)){game.camera.cut=true;}
        game.note_cuts(tick,Cuts::moved(&step.events,tick).as_ref());
        let end=changes.finish.or_else(||(tick==self.limit).then_some(Finish{win:false,reason:"time_limit".into()}));
        if let Some(end)=end{
            if end.reason.trim().is_empty()||end.reason.len()>256{return Err("finish needs a reason of 1–256 bytes".into())}
            step.events.push(Event::new(tick,"match.ended",&end.reason));
            self.result=Some(MatchEnd{tick,winner:end.win.then_some(0),reason:end.reason,active:vec![1]});
        }
        if let Some(prior)=prior_trails{
            // Validation succeeded. Release the rollback reference so recording
            // copies the histories only when a snapshot still owns them.
            *prior=Default::default();
            game.record_emitter_trails(stage,tick);
        }
        if let Some(held)=players{game.return_input(held)}
        self.tick=tick;self.orders+=step.receipts.iter().filter(|r|r.accepted).count()as u32;
        crate::parallel::discard(self.play.replace(game));
        temp.measure(5);
        Ok(step)
    }
}
#[cfg(test)]
mod freeze_tests;
#[cfg(test)]
mod flight_tests;
#[cfg(test)]
mod contact_tests;
#[cfg(test)]
mod tests{
 use super::*;
 fn start(src:&str)->Run{
    let mut p=fixtures::example();
    p.game.play=Some(Play::default());p.game.terrain=Some(Terrain::default());
    p.kits.clear();p.game.requirements.clear();
    p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,
     "entities":[{"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
        {"id":"mover","name":"Actor","components":{"Driver":{"data":{"rate":2}}}}]})).unwrap();
    p.scripts.insert(p.game.rules.clone(),src.into());
    Run::new(&p,&cook_rules(src).unwrap(),119,0).unwrap()
 }
 fn input(tick:u32,id:&str,x:f32)->Command{Command{id:id.into(),tick,action:Action::Input,input:json!({"right":x}),..Default::default()}}
 #[test]fn default_poses_share_only_empty_overrides(){
    let mut first=Presentation::default();
    let restored:Presentation=serde_json::from_value(json!(&first)).unwrap();
    assert!(first.materials.shares(&restored.materials));
    first.materials.insert("*".into(),MaterialOverride::default());
    assert!(restored.materials.is_empty());
    assert!(Presentation::default().materials.shares(&restored.materials));
 }
 #[test]fn actor_root_never_requests_fracture_joints(){
    use std::sync::{Arc,atomic::{AtomicUsize,Ordering}};
    #[derive(Clone)] struct Count(Arc<AtomicUsize>);
    impl crate::plugin::PluginState for Count{
        fn as_any(&self)->&dyn std::any::Any{self}
        fn as_any_mut(&mut self)->&mut dyn std::any::Any{self}
        fn clone_box(&self)->Box<dyn crate::plugin::PluginState>{Box::new(self.clone())}
        fn snapshot(&self)->Vec<u8>{vec![]}
        fn restore(&mut self,_:&[u8])->crate::Result<()>{Ok(())}
        fn pieces(&self,id:&str,_:f32)->Option<crate::visual::Pieces>{
            if id=="mover"{self.0.fetch_add(1,Ordering::Relaxed);}
            None
        }
    }
    let mut run=start("return {step(f){return {actors:{mover:{translation:[f.tick,1,0]}}}}}");
    run.advance(3).unwrap();
    let reads=Arc::new(AtomicUsize::new(0));
    let game=run.state.play.as_mut().unwrap();
    game.native_states.insert("counter".into(),Box::new(Count(reads.clone())));
    for _ in 0..16{
        let root=run.state.root_presentation("mover",0.5).unwrap();
        assert_eq!(root.translation,[2.5,1.,0.]);
        assert!(root.pieces.is_none());
    }
    assert_eq!(reads.load(Ordering::Relaxed),0);
    assert!(run.state.presentation("mover",0.5).is_some());
    assert!(run.state.shown(0.5).get("mover").is_some());
    assert_eq!(reads.load(Ordering::Relaxed),2);
 }
 #[test]fn a_picture_shows_every_actor_as_a_search_for_it_does(){
    let mut run=start("return {step(f){return {actors:{mover:{translation:[f.tick,1,0]}}}}}");
    run.advance(3).unwrap();
    let game=run.state.play.as_mut().unwrap();
    for i in 0..9{
        let mut p=game.poses["mover"].clone();
        p.translation[2]=i as f32;
        p.materials=BTreeMap::from([("*".to_string(),crate::MaterialOverride{opacity:Some(i as f32*0.1),..Default::default()})]).into();
        game.poses.insert(format!("n{i}"),p.clone());
        if i==6{game.poses.get_mut("n6").unwrap().visible=false}
        // One of them is new in this tick.
        if i!=4{p.translation[2]+=1.;p.visible=i!=5;game.previous.insert(format!("n{i}"),p);}
    }
    for id in ["before","n1","n2","n4a","n6","n8","z"]{
        game.physics.insert(id,&Body{enabled:id=="n2",..Default::default()},[0.;3],[0.,0.,0.,1.]).unwrap();
    }
    let names=["camera","mover","n0","n1","n2","n3","n4","n4a","n5","n6","n7","n8","nobody"];
    for alpha in [-0.25,0.,0.3,1.,1.5]{
        let shown=run.state.shown(alpha);
        // The hint might have come from any other worker.
        for from in 0..=shown.rows.len(){
            for id in names{
                assert_eq!(shown.find(id,from),shown.rows.iter().position(|r|r.id==id));
            }
        }
        for id in names.iter().chain(names.iter().rev()).chain(["n3","n3","n7","","n0"].iter()){
            let (seen,found)=(shown.get(id),run.state.presentation(id,alpha));
            assert_eq!(run.state.root_presentation(id,alpha),found);
            if *id=="n6"{
                let seen=seen.unwrap();
                assert!(!seen.visible&&!found.unwrap().visible&&seen.translation[2]==6.);
                continue
            }
            assert_eq!(seen,found,"{id} at {alpha}");
        }
        // Reserved actors can appear or disappear between two frames.
        // Replay stale indices, then hit the same slot on the next call.
        let mut hint=usize::MAX;
        for id in ["n6","n6","n1","n1","missing","n8","mover","n6"]{
            assert_eq!(shown.hidden_at(id,&mut hint),shown.hidden(id));
            assert_eq!(shown.get_at(id,&mut hint),shown.get(id));
            if let Some(expected)=shown.rows.iter().position(|r|r.id==id){assert_eq!(hint,expected)}
        }
        assert!(shown.hidden("n5").is_none());
        assert_eq!(shown.hidden("n6").unwrap().translation[2],6.);
        assert!(shown.hidden("n1").is_none());
        assert!(shown.hidden("missing").is_none());
        // A disabled body still supplies its interpolated display fields.
        let disabled=shown.get("n1").unwrap();
        assert!(!disabled.visible&&!disabled.materials.is_empty());
        assert_eq!(disabled.translation[2],2.-alpha.clamp(0.,1.));
        assert_eq!(shown.get("n5").unwrap().translation[2],5.);
    }
    run.state.play=None;
    assert!(run.state.shown(0.5).get("n1").is_none());
 }
 #[test]fn a_hierarchy_is_followed_to_its_end(){
    let family=|entities:&[Entity]|{
        let cast=Cast::new(true,entities);
        SceneHierarchy::new(true,&cast,&Actors::new(&cast,&Actors::default()))
    };
    for n in [40,4096]{
        let mut entities:Vec<Entity>=(0..n).map(|i|serde_json::from_value(json!({"id":format!("n{i}"),"name":"Link",
            "components":{"Transform":{"translation":[0.25,0,0]}}})).unwrap()).collect();
        for i in 1..n{entities[i].parent=Some(format!("n{}",i-1))}
        entities[n-1].components.emitter=Some(serde_json::from_value(json!({"kind":"spark","rate":1,"color":"#ffffff",
            "simulation":{"space":"local"}})).unwrap());
        // The emitter rides on the only actor, at the very top.
        entities[0].components.driver=Some(Driver::default());
        let specs=EmitterSpec::list(&Terrain::default(),&Cast::new(false,&entities));
        assert_eq!(specs[0].mount_actor.as_deref(),Some("n0"));
        assert_eq!(specs[0].local.w_axis.x,(n-1)as f32*0.25);
        let h=family(&entities);
        let end=format!("n{}",n-1);
        assert!(h.is_descendant_of(&end,"n0")&&!h.is_descendant_of("n0",&end));
        assert!(h.ancestors(&end).into_iter().eq((0..n-1).rev().map(|i|format!("n{i}"))));
        assert!(h.descendants("n0",None).into_iter().eq((1..n).map(|i|(format!("n{i}"),i))));
        assert_eq!(h.descendants("n0",Some(35)).len(),35);
    }
    // Siblings keep their order, each before its own children.
    let mut entities:Vec<Entity>=[("r",""),("b1","b"),("a","r"),("b","r"),("a1","a"),("a2","a")].into_iter().map(|(id,above)|{
        let mut e:Entity=serde_json::from_value(json!({"id":id,"name":"Link","components":{}})).unwrap();
        e.parent=Some(above.to_string()).filter(|v|!v.is_empty());
        e
    }).collect();
    let h=family(&entities);
    let below:Vec<_>=h.descendants("r",None).into_iter().map(|(id,_)|id).collect();
    assert_eq!(below,["a","a1","a2","b","b1"]);
    // A loop ends.
    entities[0].parent=Some("b1".into());
    let h=family(&entities);
    assert!(!h.is_descendant_of("a","x")&&h.ancestors("a").len()==6&&h.descendants("r",None).len()==6);
 }
 #[test]fn a_long_chain_of_parents_needs_no_more_stack_than_a_short_one(){
    // Every parent moves its child, and the last entity emits.
    let n=4096;
    let mut entities:Vec<Entity>=(0..n).map(|i|serde_json::from_value(json!({"id":format!("n{i}"),"name":"Link",
        "components":{"Transform":{"translation":[0.25,0.5,0]}}})).unwrap()).collect();
    for i in 1..n{entities[i].parent=Some(format!("n{}",i-1))}
    entities[n-1].components.emitter=Some(serde_json::from_value(json!({"kind":"spark","rate":1,"color":"#ffffff",
        "simulation":{"space":"world"}})).unwrap());
    // The main thread of a program on Windows has this much.
    std::thread::Builder::new().stack_size(1<<20).spawn(move||{
        let cast=Cast::new(true,&entities);
        let h=SceneHierarchy::new(true,&cast,&Actors::new(&cast,&Actors::default()));
        assert!(h.order().eq(entities.iter().map(|e|&e.id)));
        let specs=EmitterSpec::list(&Terrain::default(),&cast);
        assert_eq!(specs[0].static_pos,[n as f32*0.25,n as f32*0.5,0.]);
    }).unwrap().join().unwrap();
 }
 #[test]fn what_rests_keeps_its_exact_pose_between_ticks(){
    // Blending these with themselves changes the last bit for some alphas.
    let q=Quat::from_euler(glam::EulerRot::YXZ,0.7,0.31,-1.9).to_array();
    let rest=Presentation{translation:[12.7,-0.3,88.1],rotation:q,scale:[1.1,0.7,1.3],..Default::default()};
    let moved=Presentation{translation:[13.7,-0.3,88.1],..rest.clone()};
    for k in 0..200{
        let t=k as f32/200.;
        let at=rest.sample(&rest,t);
        assert_eq!((at.translation,at.rotation,at.scale),(rest.translation,rest.rotation,rest.scale));
    }
    let half=moved.sample(&rest,0.5);
    assert!((half.translation[0]-13.2).abs()<1e-5);
    assert_eq!(half.rotation,q);
 }
 #[test]fn a_tick_shares_the_poses_it_came_from(){
    let mut r=start("return {step(f){return {actors:{mover:{translation:[f.tick,0,0]}}}}}");
    r.advance(3).unwrap();
    let before=r.state.clone();
    r.advance(1).unwrap();
    let (old,new)=(before.play.as_ref().unwrap(),r.state.play.as_ref().unwrap());
    // The last tick's poses are the previous ones now, without a copy of either.
    assert!(new.previous.shares(&old.poses));
    assert_eq!((old.poses["mover"].translation[0],new.poses["mover"].translation[0]),(3.,4.));
    let text=serde_json::to_string(new).unwrap();
    assert_eq!(serde_json::from_str::<Arcade>(&text).unwrap(),*new);
 }
 #[test]fn scripted_movement_and_replay(){
    let mut r=start(r#"
      function step(f) {
        const x=(f.state.x||0)+(f.input.right||0)*f.actors.mover.data.rate
        return {state:{x},actors:{mover:{translation:[x,0,0],tint:[1,0.2,0.08]}},
          ui:{stats:[{label:"X",value:x}]},camera:{eye:[x,4,7],target:[x,0,0],fov:53},
          sounds:f.pressed.right?["chime"]:[],
          events:f.released.right?[{kind:"stop",detail:{x}}]:[],
          finish:f.tick===250?{win:x===200,reason:"travel"}:null}
      }
      return {step}"#);
    r.enqueue(input(1,"go",1.)).unwrap();
    r.enqueue(input(101,"stop",0.)).unwrap();
    r.advance(7).unwrap();
    assert_eq!(r.state.presentation("mover",0.5).unwrap().translation[0],13.);
    r.advance(122).unwrap();
    let saved=r.recording();r.advance(170).unwrap();
    assert_eq!(r.state.result.as_ref().unwrap().winner,Some(0));
    assert_eq!(r.events.iter().filter(|e|e.kind=="audio"||e.kind=="game.stop").count(),2);
    let end=r.state.digest();r.seek(95).unwrap();r.advance(155).unwrap();assert_eq!(end,r.state.digest());
    r.restore(&saved).unwrap();r.advance(140).unwrap();assert_eq!(end,r.state.digest());
    let mut branch=r.branch(5).unwrap();branch.enqueue(input(6,"back",-1.)).unwrap();branch.advance(245).unwrap();
    assert_ne!(end,branch.state.digest());assert_eq!(branch.state.result.unwrap().winner,None);
 }
 // JavaScript reads 1.0 and writes 1. A recording must survive that, whoever wrote it.
 #[test]fn recordings_survive_a_reader_that_rewrites_whole_numbers(){
    let source=r#"
      function step(f) {
        const x=(f.state.x||0)+(f.input.right||0)
        return {state:{x},actors:{mover:{translation:[x,0,0]}},camera:{eye:[x,4,7],target:[x,0,0],fov:53}}
      }
      return {step}"#;
    let rewritten=|r:&Recording|{let mut v=json!(r);crate::portable_numbers(&mut v);serde_json::from_value::<Recording>(v).unwrap()};
    // Devices give 1.0 and pages give 1. Both record the same text.
    let (mut desktop,mut web)=(start(source),start(source));
    for (r,held) in [(&mut desktop,json!({"right":1.0,"up":-0.0,"uiEvents":[{"kind":"set","at":[2.0,0.5]}]})),
                     (&mut web,json!({"right":1,"up":0,"uiEvents":[{"kind":"set","at":[2,0.5]}]}))]{
        r.control(held).unwrap();r.advance(3).unwrap();r.control(json!({"right":0.25})).unwrap();r.advance(3).unwrap();
    }
    let new=desktop.recording();
    assert_eq!(serde_json::to_string(&new).unwrap(),serde_json::to_string(&web.recording()).unwrap());
    assert_eq!(rewritten(&new),new);
    // An older desktop recording keeps its own spelling and fingerprint.
    let mut old=start(source);
    old.enqueue(Command{input:json!({"right":1.0,"uiEvents":[{"kind":"set","at":2}]}),..input(1,"axes-1",1.)}).unwrap();
    old.advance(6).unwrap();
    let written=old.recording();
    assert!(serde_json::to_string(&written).unwrap().contains(r#""right":1.0"#));
    for r in [&mut desktop,&mut web]{
        r.restore(&written).unwrap();assert_eq!(r.recording(),written);
        // A copy that a page already rewrote gets the spelling back.
        r.restore(&rewritten(&written)).unwrap();assert_eq!(r.recording(),written);
    }
    // A journal that was kept while this was played gives the same run back, without a digest.
    let mut kept=start(source);kept.enqueue(written.inputs[0].clone()).unwrap();
    let mut lines=vec![];
    for n in [2,1,3]{let after=kept.state.tick;kept.advance(n).unwrap();lines.push(json!(kept.stretch(after)).to_string());}
    let read=|n:usize|Recording::joined(lines[..n].iter().map(|l|serde_json::from_str(l).unwrap())).unwrap();
    assert_eq!((read(1).ticks,read(3).inputs),(2,written.inputs.clone()));
    assert!(read(3).digest.is_empty());
    desktop.restore(&read(3)).unwrap();assert_eq!(desktop.recording(),written);
    desktop.reset(1,0).unwrap();desktop.restore_across(&read(3)).unwrap();assert_eq!(desktop.recording(),written);
    let mut changed=read(3);changed.ticks=5;
    assert_eq!(desktop.restore(&changed),Err("recording_mismatch".into()));
    // A line that is not the next one ends it.
    let gap=[lines[0].as_str(),lines[0].as_str(),lines[2].as_str()].map(|l|serde_json::from_str(l).unwrap());
    assert_eq!(Recording::joined(gap).unwrap().ticks,2);
    // The fingerprint still finds a changed value.
    let mut damaged=rewritten(&written);damaged.inputs[0].input["right"]=json!(0.9999);
    assert_eq!(desktop.restore(&damaged),Err("recording_mismatch".into()));
    // A recording of an older engine says so, whichever removed field comes first.
    for field in ["groups","target","append"]{
        let mut v=json!(written);v["inputs"][0][field]=Value::Null;
        let error=serde_json::from_value::<Recording>(v).unwrap_err().to_string();
        assert!(error.starts_with("incompatible_recording")&&error.contains("Record it again"),"{error}");
    }
    // Sending the same command again is not a conflict because of its spelling.
    assert_eq!(old.issue(Command{input:json!({"right":1,"uiEvents":[{"kind":"set","at":2.0}]}),..input(1,"axes-1",1.)}),Ok(1));
 }
 #[test]fn debug_draw_is_carried_for_presentation_and_absent_from_state(){
    let script=|debug:&str|format!(r#"
      function step(f) {{
        const x=(f.state.x||0)+(f.input.right||0)
        return {{state:{{x}},actors:{{mover:{{translation:[x,0,0]}}}},camera:{{eye:[x,4,7],target:[x,0,0],fov:53}}{debug}}}
      }}
      return {{step}}"#);
    let drawn=script(r##",debug:x%2?{lines:[{from:[0,0,0],to:[x,1,0],color:"#ff0000"}],labels:[{at:[x,2,0],text:"x="+x}],junk:[1,{a:null}]}:null"##);
    let mut with=start(&drawn);let mut without=start(&script(""));
    for r in [&mut with,&mut without]{r.enqueue(input(1,"go",1.)).unwrap();r.advance(7).unwrap();}
    // The value arrives as returned, replaced each tick and cleared by null.
    let layer=|r:&Run|r.state.play.as_ref().unwrap().debug.shared().map(|v|(**v).clone());
    assert_eq!(layer(&with).unwrap()["lines"][0]["to"],json!([7,1,0]));
    assert_eq!(layer(&with).unwrap()["labels"][0]["text"],"x=7");
    assert!(layer(&without).is_none());
    with.advance(1).unwrap();without.advance(1).unwrap();
    assert!(layer(&with).is_none());
    with.advance(1).unwrap();without.advance(1).unwrap();
    assert!(layer(&with).is_some());
    // Same simulation: digest, serialized state, events and recording agree.
    assert_eq!(with.state.digest(),without.state.digest());
    assert_eq!(with.state,without.state);
    let text=serde_json::to_string(&with.state).unwrap();
    assert_eq!(text,serde_json::to_string(&without.state).unwrap());
    assert!(!text.contains("debug")&&!text.contains("x=9"));
    assert_eq!(serde_json::to_value(&with.events).unwrap(),serde_json::to_value(&without.events).unwrap());
    let (a,b)=(with.recording(),without.recording());
    assert_eq!(a.digest,b.digest);
    assert_eq!(serde_json::to_string(&a.inputs).unwrap(),serde_json::to_string(&b.inputs).unwrap());
    assert!(!serde_json::to_string(&a).unwrap().contains("debug"));
    // Restore and seek reproduce the same digest, and a seek shows that tick's set.
    with.advance(20).unwrap();without.advance(20).unwrap();
    let end=with.state.digest();assert_eq!(end,without.state.digest());
    with.restore(&a).unwrap();with.advance(20).unwrap();assert_eq!(end,with.state.digest());
    with.seek(5).unwrap();
    assert_eq!(layer(&with).unwrap()["lines"][0]["to"],json!([5,1,0]));
    // A restored state starts with an empty layer until the next step.
    let copy:crate::sim::State=serde_json::from_str(&text).unwrap();
    assert!(copy.play.as_ref().unwrap().debug.shared().is_none());
    // Malformed debug content never fails a tick.
    let mut odd=start(&script(r#",debug:f.tick<3?"text":[1,2,3]"#));
    odd.advance(5).unwrap();
    assert_eq!(layer(&odd).unwrap(),json!([1,2,3]));
 }
 #[test]fn probe_target_is_optional_and_independent_of_the_camera_ray(){
    let a:Lens=serde_json::from_str(r#"{"eye":[1,70,55],"target":[1,37,4],"fov":36}"#).unwrap();
    a.validate().unwrap();
    assert!(a.interpolated(&a,0.4).probe_target.is_none());
    assert!(serde_json::to_value(&a).unwrap().get("probeTarget").is_none());
    let mut b=a.clone();
    b.probe_target=Some([5.,7.,-6.]);
    let at=b.interpolated(&a,0.5);
    assert_eq!(at.probe_target,Some([3.,22.,-1.]));
    assert_eq!(at.eye,a.eye);
    assert_eq!(at.target,a.target);
    assert_eq!(a.interpolated(&b,0.5).probe_target,at.probe_target);
    b.cut=true;
    assert_eq!(b.interpolated(&a,0.1),b);
    assert_eq!(serde_json::to_value(&b).unwrap()["probeTarget"][1],7.);
    for n in [100_001.,f32::NAN,f32::NEG_INFINITY]{
        b.probe_target=Some([0.,n,0.]);
        assert!(b.validate().unwrap_err().contains("probeTarget"));
    }
 }
 #[test]fn camera_arm_script_records_requests_and_fails_bad_edits_atomically(){
    let mut r=start(r#"return {step(f) {
       return {camera:{eye:[f.tick,2,6],target:[f.tick,1,0],fov:52,
         arm:{subjects:[[f.tick,1,0,1]],ignore:"mover",maxFov:78,margin:f.tick<9?0.08:0.8}}}
    }}"#);
    r.advance(8).unwrap();
    let play=r.state.play.as_ref().unwrap();
    let lens=play.camera.interpolated(&play.previous_camera,0.5);
    assert_eq!(lens.eye[0],7.5);
    assert_eq!(lens.arm.unwrap().subjects[0][0],7.5);
    let saved=r.recording();
    let last=r.state.digest();
    r.seek(3).unwrap();
    r.advance(5).unwrap();
    assert_eq!(last,r.state.digest());
    r.restore(&saved).unwrap();
    assert_eq!(last,r.state.digest());
    assert!(r.step().is_err());
    assert_eq!(last,r.state.digest());
 }
 #[test]fn runtime_atomic_errors(){
    for err in ["{actors:{unknown:{}}}","{camera:{eye:[0,0,0],target:[0,0,0],fov:60}}","{state:{x:0/0}}","{events:[{kind:'a'}],actors:{mover:{tint:[-1,2,1]}}}","{state:{x:undefined}}","{actors:{mover:{tint:'red'}}}","{actors:{mover:{tint:'#fff'}}}"]{
        let src=format!("return {{step(f){{return f.tick===1?{{state:{{done:1}}}}:{err} }} }}");
        let mut r=start(&src);r.step().unwrap();let d=r.state.digest();let e=r.events.len();
        assert!(r.step().is_err(),"accepted {src}");assert_eq!(d,r.state.digest());assert_eq!(r.events.len(),e);
    }
 }
 #[test]fn output_errors_include_json_paths(){
    for (body,want) in [
        ("{state:{wsub:undefined}}","gameplay output contains undefined at state.wsub"),
        ("{state:{items:[1,2,undefined]}}","gameplay output contains undefined at state.items[2]"),
        ("{actors:{mover:{tint:[1,0/0,0]}}}","invalid gameplay number at actors.mover.tint[1]"),
    ]{
        let mut r=start(&format!("return {{step(){{return {body}}}}}"));
        let err=r.step().unwrap_err();
        assert!(err.contains(want),"got: {err}");
    }
 }
 #[test]fn runtime_hex_and_linear_tint(){
    let mut r=start(r##"return {step(f){
        if(f.tick===1)return {actors:{mover:{tint:"#ff8000"}}}
        if(f.tick===2)return {actors:{mover:{tint:null}}}
        if(f.tick===3)return {actors:{mover:{tint:"#00FF40"}}}
        return {actors:{mover:{tint:[0.5,0.25,0.125]}}}
    }}"##);
    r.step().unwrap();
    let t1=r.state.presentation("mover",1.).unwrap().tint;
    let g128=(128./255.)*(128./255.);
    assert!((t1[0]-1.).abs()<1e-6 && (t1[1]-g128).abs()<1e-6 && t1[2].abs()<1e-6,"{t1:?}");
    r.step().unwrap();
    // tint: null leaves existing tint untouched
    assert_eq!(r.state.presentation("mover",1.).unwrap().tint,t1);
    r.step().unwrap();
    let t3=r.state.presentation("mover",1.).unwrap().tint;
    let b64=(64./255.)*(64./255.);
    assert!(t3[0].abs()<1e-6 && (t3[1]-1.).abs()<1e-6 && (t3[2]-b64).abs()<1e-6,"{t3:?}");
    r.step().unwrap();
    assert_eq!(r.state.presentation("mover",1.).unwrap().tint,[0.5,0.25,0.125]);
 }
 #[test]fn runtime_params_triggers_gpu_and_replay(){
    let mut p=fixtures::example();
    let mut play=Play::default();
    play.params.insert("fuse.progress".into(),serde_json::from_value(json!({
        "type":"number","default":0.0,"min":0.0,"max":1.0,"unit":"fraction","slot":0
    })).unwrap());
    play.params.insert("beacon.color".into(),serde_json::from_value(json!({
        "type":"color","default":"#ffffff","writers":["script"]
    })).unwrap());
    play.triggers.insert("explosion".into(),serde_json::from_value(json!({
        "description":"Detonate the charge","slot":0
    })).unwrap());
    p.game.play=Some(play);
    p.game.terrain=Some(Terrain::default());
    p.kits.clear();p.game.requirements.clear();
    p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,
     "entities":[{"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
        {"id":"mover","name":"Actor","components":{"Driver":{"data":{"rate":2}}}}]})).unwrap();
    let src=r##"return {step(f){
        const blasts=(f.state.blasts||0)+(f.triggers||[]).filter(t=>t.name==="explosion").length;
        const x=(f.state.x||0)+(f.input.right||0);
        const progress=f.params["fuse.progress"];
        const out={state:{x,blasts,progress},camera:{eye:[0,4,7],target:[0,0,0],fov:45}};
        if(blasts>0)out.params={"beacon.color":"#ff8000"};
        return out;
    }}"##;
    p.scripts.insert(p.game.rules.clone(),src.into());
    let mut r=Run::new(&p,&cook_rules(src).unwrap(),119,0).unwrap();
    // Schema discovery
    let desc=r.describe_params(None);
    assert_eq!(desc["params"]["fuse.progress"]["slot"],0);
    assert_eq!(desc["triggers"]["explosion"]["gpuSlot"],64);
    // Validation errors: out of range, wrong writer, unknown param
    assert!(r.set_param("fuse.progress",json!(1.5)).is_err());
    assert!(r.set_param("beacon.color",json!("#ff0000")).is_err());
    assert!(r.set_param("missing",json!(1)).is_err());
    // Hold an axis, then set param + fire trigger on tick 2 without losing held axis
    r.enqueue(input(1,"go",1.)).unwrap();
    r.step().unwrap();
    r.set_param("fuse.progress",json!(0.65)).unwrap();
    r.trigger("explosion",json!({"force":2})).unwrap();
    r.step().unwrap();
    let s=&r.state.play.as_ref().unwrap().state;
    assert_eq!(s["x"],2); // held axis stayed active!
    assert_eq!(s["blasts"],1);
    assert!((s["progress"].as_f64().unwrap()-0.65).abs()<1e-5);
    assert_eq!(r.state.play.as_ref().unwrap().camera.fov,45.); // camera FOV independent!
    // GPU buffer packing at tick 2 (exact trigger tick)
    let gpu2=r.gpu_params(None);
    assert!((gpu2[0][0]-0.65).abs()<1e-6);
    assert_eq!(gpu2[64],[1.,2.,0.,1.]);
    // Advance 3 more ticks: trigger does NOT re-fire, elapsed ticks advances
    r.advance(3).unwrap();
    assert_eq!(r.state.play.as_ref().unwrap().state["blasts"],1);
    assert_eq!(r.events.iter().filter(|e|e.kind=="trigger.explosion").count(),1);
    let gpu5=r.gpu_params(None);
    assert_eq!(gpu5[64],[1.,2.,3.,0.]);
    // Pause preview override updates GPU buffer without changing committed digest
    let d5=r.state.digest();
    let mut preview=BTreeMap::new();
    preview.insert("fuse.progress".into(),ParamValue::Number(0.25));
    assert!((r.gpu_params(Some(&preview))[0][0]-0.25).abs()<1e-6);
    assert_eq!(r.state.digest(),d5);
    // Recording, seek, restore and branch all reproduce identically with 1 blast
    let rec=r.recording();
    r.seek(1).unwrap();
    assert_eq!(r.state.play.as_ref().unwrap().state["blasts"],0);
    r.advance(4).unwrap();
    assert_eq!(r.state.digest(),d5);
    assert_eq!(r.events.iter().filter(|e|e.kind=="trigger.explosion").count(),1);
    r.restore(&rec).unwrap();
    assert_eq!(r.state.digest(),d5);
    // Whole parameters are written like whole axes. Older recordings wrote them as 1.0.
    let mut whole=r.branch(2).unwrap();
    whole.set_param("fuse.progress",json!(1.0)).unwrap();whole.advance(1).unwrap();
    let new=whole.recording();
    let sent=|r:&Recording|r.inputs.last().unwrap().input.to_string();
    assert_eq!(sent(&new),r#"{"params":{"fuse.progress":1}}"#);
    whole=r.branch(2).unwrap();
    whole.enqueue(Command{input:json!({"params":{"fuse.progress":1.0}}),..new.inputs.last().unwrap().clone()}).unwrap();
    whole.advance(1).unwrap();
    let old=whole.recording();let mut rewritten=old.clone();rewritten.inputs.last_mut().unwrap().input=json!({"params":{"fuse.progress":1}});
    assert_eq!((old.digest.as_str(),sent(&old).as_str()),(new.digest.as_str(),r#"{"params":{"fuse.progress":1.0}}"#));
    whole.restore(&rewritten).unwrap();assert_eq!(whole.recording(),old);
    let mut fork=r.branch(2).unwrap();
    fork.set_param("fuse.progress",json!(0.9)).unwrap();
    fork.advance(3).unwrap();
    assert_ne!(fork.state.digest(),d5);
    assert!((fork.gpu_params(None)[0][0]-0.9).abs()<1e-6);
 }
 fn door(src:&str)->Run{
    let mut p=fixtures::example();
    p.game.terrain=Some(Terrain::default());
    p.kits.clear();p.game.requirements.clear();
    p.game.play=Some(serde_json::from_value(json!({"physics":{"gravity":[0,0,0],"joints":[
        {"id":"door.hinge","a":"door","b":"frame","anchorA":[-0.5,0,0],
         "kind":{"type":"hinge","axisA":[0,1,0],"axisB":[0,1,0],"limits":[0,1.5]}},
        {"a":"door","b":"frame","kind":{"type":"rope","length":4}}]}})).unwrap());
    let body=|kind:&str|json!({"kind":kind,"shape":{"type":"box","halfExtents":[0.5,0.05,0.05]},"terrain":false});
    p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,
     "entities":[{"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
        {"id":"door","name":"Door","components":{"Transform":{"translation":[0.5,5,0]},"Driver":{},"Body":body("dynamic")}},
        {"id":"frame","name":"Frame","components":{"Transform":{"translation":[0,5,0]},"Body":body("static")}}]})).unwrap();
    p.scripts.insert(p.game.rules.clone(),src.into());
    Run::new(&p,&cook_rules(src).unwrap(),119,0).unwrap()
 }
 #[test]fn scripts_read_and_tune_named_joints(){
    let mut r=door(r#"return {step(f){
        const hinge=f.joints["door.hinge"]
        const state={angle:hinge.angle,names:Object.keys(f.joints)}
        if(f.tick===1)return {state,joints:{"door.hinge":{motorSpeed:2,maxTorque:5}}}
        if(f.tick===150)return {state,joints:{"door.hinge":{limits:[0,0.5],maxTorque:0}}}
        return {state}
    }}"#);
    r.advance(140).unwrap();
    let angle=|r:&Run|r.state.play.as_ref().unwrap().state["angle"].as_f64().unwrap();
    assert!((angle(&r)-1.5).abs()<0.002,"{}",angle(&r));
    // Only named joints are reported.
    assert_eq!(r.state.play.as_ref().unwrap().state["names"],json!(["door.hinge"]));
    let saved=r.recording();
    r.advance(160).unwrap();
    assert!((angle(&r)-0.5).abs()<0.002,"{}",angle(&r));
    let end=r.state.digest();
    r.seek(100).unwrap();r.advance(200).unwrap();assert_eq!(end,r.state.digest());
    r.restore(&saved).unwrap();r.advance(160).unwrap();assert_eq!(end,r.state.digest());
    // A bad edit names the joint and fails the tick.
    for (src,expect) in [("{nobody:{}}","joints.nobody: Unknown joint nobody"),("{'door.hinge':{limits:[2,1]}}","joints.door.hinge: "),("{'door.hinge':7}","joints.door.hinge: ")]{
        let mut bad=door(&format!("return {{step(f){{return {{joints:{src}}}}}}}"));
        let error=bad.advance(1).unwrap_err();
        assert!(error.contains(expect),"{error}");
    }
 }
 #[test]fn a_billboard_preserves_the_simulated_pose_and_clears_explicitly(){
    let mut r=start(r#"return {step(f){
        if(f.tick===1)return {actors:{mover:{translation:[2,3,4],billboard:{axis:[0,2,1],anchor:.2,clearance:2,sortCenter:.5,sortClearance:3}}}}
        if(f.tick===2)return {actors:{mover:{scale:[2,2,2]}}}
        return {actors:{mover:{billboard:null}}}
    }}"#);
    r.advance(2).unwrap();
    let pose=r.state.presentation("mover",0.5).unwrap();
    assert_eq!(pose.translation,[2.,3.,4.]);
    assert_eq!(pose.billboard.unwrap().sort_clearance,Some(3.));
    assert_eq!(pose.billboard.unwrap().axis,Some([0.,2.,1.]));
    let saved=serde_json::to_string(&pose).unwrap();
    assert_eq!(serde_json::from_str::<Presentation>(&saved).unwrap(),pose);
    r.step().unwrap();
    assert!(!serde_json::to_string(&r.state.presentation("mover",1.).unwrap()).unwrap().contains("billboard"));
    for bad in ["{axis:[0,0,0]}","{axis:[0,1]}","{axis:[2,1,3],roll:.2}","{clearance:-1}","{roll:101}","{sortClearance:99999}","{anchor:500}","{foo:1}","true"]{
        assert!(start(&format!("return {{step(f){{return {{actors:{{mover:{{billboard:{bad}}}}}}}}}}}")).step().is_err(),"{bad}");
    }
 }
 #[test]fn a_script_moves_an_actor_in_the_order_of_see_through_things(){
    let mut plain=start("return {step(f){return {actors:{mover:{translation:[f.tick,0,0]}}}}}");
    plain.advance(2).unwrap();
    assert!(!serde_json::to_string(&plain.state).unwrap().contains("sortOffset"));
    let mut r=start(r#"return {step(f){
        if(f.tick===1)return {actors:{mover:{sortOffset:-4}}}
        if(f.tick===2)return {actors:{mover:{sortOffset:-6}},state:{seen:f.actors.mover.sortOffset}}
        if(f.tick===3)return {actors:{mover:{sortOffset:2,snap:true}}}
        return {actors:{mover:{sortOffset:0}}}
    }}"#);
    let at=|r:&Run,part:f32|r.state.presentation("mover",part).unwrap().sort_offset;
    r.step().unwrap();assert_eq!(at(&r,1.),-4.);
    r.step().unwrap();assert_eq!((at(&r,1.),at(&r,0.5)),(-6.,-5.));
    assert_eq!(r.state.play.as_ref().unwrap().state["seen"],-4);
    r.step().unwrap();assert_eq!((at(&r,1.),at(&r,0.5)),(2.,2.));
    r.step().unwrap();assert_eq!(at(&r,1.),0.);
    for bad in ["-10001","10001","'near'"]{
        assert!(start(&format!("return {{step(f){{return {{actors:{{mover:{{sortOffset:{bad}}}}}}}}}}}")).step().is_err(),"{bad}");
    }
 }
 #[test]fn runtime_actor_material_overrides_interpolate_reset_and_keep_digest_stable(){
    // Unused overrides must not appear in serialized state (preserves State::digest).
    let mut plain=start("return {step(f){return {actors:{mover:{translation:[f.tick,0,0]}}}}}");
    plain.advance(3).unwrap();
    let plain_json=serde_json::to_string(&plain.state).unwrap();
    for field in ["roughness","metallic","wetness","wetnessDirect","layerBlend","layerBlendOffset","materialParams","passParams","decals","renderTargets"]{
        assert!(!plain_json.contains(field),"unused field {field} leaked into state JSON");
    }

    let mut r=start(r#"return {step(f){
        if(f.tick===1)return {actors:{mover:{roughness:0.2,metallic:0.8,wetness:0.4,wetnessDirect:true,layerBlend:0.2}}}
        if(f.tick===2)return {actors:{mover:{roughness:0.8,metallic:0.4,wetness:1.0,layerBlend:0.8}}}
        if(f.tick===3)return {actors:{mover:{layerBlendOffset:-0.5}}}
        if(f.tick===4)return {actors:{mover:{layerBlendOffset:0.5}}}
        if(f.tick===5)return {actors:{mover:{roughness:null,metallic:null,wetness:null,wetnessDirect:null,layerBlendOffset:null}}}
        return {}
    }}"#);
    r.step().unwrap();
    let p1=r.state.presentation("mover",1.).unwrap();
    assert_eq!(p1.roughness,Some(0.2));
    assert_eq!(p1.metallic,Some(0.8));
    assert_eq!(p1.wetness,Some(0.4));
    assert_eq!(p1.wetness_direct,Some(true));
    assert_eq!(p1.layer_blend,Some(0.2));
    assert_eq!(p1.layer_blend_offset,None);

    r.step().unwrap();
    let mid=r.state.presentation("mover",0.5).unwrap();
    assert!((mid.roughness.unwrap()-0.5).abs()<1e-5);
    assert!((mid.metallic.unwrap()-0.6).abs()<1e-5);
    assert!((mid.wetness.unwrap()-0.7).abs()<1e-5);
    assert!((mid.layer_blend.unwrap()-0.5).abs()<1e-5);
    assert_eq!(mid.wetness_direct,Some(true));

    // Setting layerBlendOffset mutually clears layerBlend.
    r.step().unwrap();
    let p3=r.state.presentation("mover",1.).unwrap();
    assert_eq!(p3.layer_blend,None);
    assert_eq!(p3.layer_blend_offset,Some(-0.5));

    r.step().unwrap();
    let mid4=r.state.presentation("mover",0.5).unwrap();
    assert!(mid4.layer_blend_offset.unwrap().abs()<1e-5);

    // Passing null clears overrides back to authored material.
    let saved=r.recording();
    r.step().unwrap();
    let p5=r.state.presentation("mover",1.).unwrap();
    assert_eq!((p5.roughness,p5.metallic,p5.wetness,p5.wetness_direct,p5.layer_blend,p5.layer_blend_offset),(None,None,None,None,None,None));

    // Replay & restore parity.
    let end=r.state.digest();
    r.seek(2).unwrap();r.advance(3).unwrap();assert_eq!(end,r.state.digest());
    r.restore(&saved).unwrap();r.step().unwrap();assert_eq!(end,r.state.digest());

    // Atomic validation errors leave state untouched.
    for bad in [
        "{actors:{mover:{roughness:-0.1}}}",
        "{actors:{mover:{roughness:1.1}}}",
        "{actors:{mover:{metallic:1.2}}}",
        "{actors:{mover:{wetness:-0.2}}}",
        "{actors:{mover:{layerBlend:1.5}}}",
        "{actors:{mover:{layerBlendOffset:-1.5}}}",
        "{actors:{mover:{layerBlendOffset:1.5}}}",
        "{actors:{mover:{layerBlend:0.5,layerBlendOffset:0.2}}}",
    ]{
        let mut t=start(&format!("return {{step(f){{return f.tick===1?{{state:{{ok:1}}}}:{bad}}}}}"));
        t.step().unwrap();
        let d=t.state.digest();
        assert!(t.step().is_err(),"expected error for {bad}");
        assert_eq!(t.state.digest(),d);
    }
 }
 #[test]fn sdk_visual_material_overrides_and_projection(){
    let mut p=fixtures::example();
    p.game.terrain=Some(Terrain::default());
    p.kits.clear();p.game.requirements.clear();
    p.game.play=Some(serde_json::from_value(json!({
        "sdk":{
            "version":1,
            "actorView":{"fields":["translation","roughness","metallic","wetness","wetnessDirect","layerBlend","layerBlendOffset"]},
            "behaviors":{
                "mat":{
                    "script":"mat.psy",
                    "read":["Visual"],
                    "write":["Visual"],
                    "hooks":["onTick"],
                    "state":{"type":"object","properties":{
                        "seenR":{"type":"number"},
                        "seenWd":{"type":"boolean"},
                        "seenLbo":{"type":"number"}
                    }}
                }
            }
        }
    })).unwrap());
    p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,
      "entities":[
        {"id":"camera","name":"Cam","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
        {"id":"mover","name":"Actor","components":{"Driver":{"bindings":{"m":{"module":"mat"}}}}}
      ]})).unwrap();
    let world_src=r#"return {step(f){
        const a=f.actors.mover
        return {state:{tick:f.tick,r:a.roughness??null,m:a.metallic??null,wd:a.wetnessDirect??null,lb:a.layerBlend??null,lbo:a.layerBlendOffset??null}}
    }}"#;
    let beh_src=r#"return {onTick(c){
        if(c.tick===1){c.change(c.me,{roughness:0.25,metallic:0.9,wetness:0.75,wetnessDirect:true,layerBlendOffset:0.4})}
        if(c.tick===2){
            const v=c.read(c.me,"Visual")
            c.state={seenR:v.roughness,seenWd:v.wetnessDirect,seenLbo:v.layerBlendOffset}
            c.change(c.me,{roughness:null,layerBlend:0.6})
        }
    }}"#;
    p.scripts.insert(p.game.rules.clone(),world_src.into());
    p.scripts.insert("mat.psy".into(),beh_src.into());
    let code=cook_rules(&crate::sdk::link(&p,&p.scripts[&p.game.rules]).unwrap()).unwrap();
    let mut r=Run::new(&p,&code,119,0).unwrap();
    r.step().unwrap();
    let pose1=r.state.presentation("mover",1.).unwrap();
    assert_eq!(pose1.roughness,Some(0.25));
    assert_eq!(pose1.metallic,Some(0.9));
    assert_eq!(pose1.wetness,Some(0.75));
    assert_eq!(pose1.wetness_direct,Some(true));
    assert_eq!(pose1.layer_blend_offset,Some(0.4));
    r.step().unwrap();
    let st=&r.state.play.as_ref().unwrap().state;
    assert_eq!(st["r"],json!(0.25));
    assert_eq!(st["wd"],json!(true));
    assert!((st["lbo"].as_f64().unwrap()-0.4).abs()<1e-6,"{st}");
    let pose2=r.state.presentation("mover",1.).unwrap();
    assert_eq!(pose2.roughness,None);
    assert_eq!(pose2.layer_blend,Some(0.6));
    assert_eq!(pose2.layer_blend_offset,None);
    r.step().unwrap();
    let st3=&r.state.play.as_ref().unwrap().state;
    assert_eq!(st3["r"],Value::Null);
    assert!((st3["lb"].as_f64().unwrap()-0.6).abs()<1e-6,"{st3}");
    assert_eq!(st3["lbo"],Value::Null);
    let saved=r.recording();
    let d=r.state.digest();
    r.seek(0).unwrap();r.advance(3).unwrap();assert_eq!(r.state.digest(),d);
    r.restore(&saved).unwrap();assert_eq!(r.state.digest(),d);
 }
 #[test]fn dynamic_gpu_material_and_pass_params_validate_interpolate_and_emit_uniforms(){
    let mut p=fixtures::example();
    p.game.play=Some(Play::default());p.game.terrain=Some(Terrain::default());
    p.kits.clear();p.game.requirements.clear();
    p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,
      "entities":[
        {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
        {"id":"mover","name":"Actor","components":{"Driver":{},"Visual":{"kind":"box"}}}
      ]})).unwrap();
    let no_gpu_sim=p.simulation_id();
    let graph:crate::graphics::Graph=serde_json::from_value(json!({
        "version":1,
        "budget":{"width":512,"height":512,"bytes":16777216,"operationsPerPixel":256},
        "materials":[{
            "id":"pulse",
            "entities":["mover"],
            "params":[0.25,0.5,0.75,1.0],
            "source":"return SurfaceOutput(p.params.rgb, p.params.w, p.metallic, vec3f(0.));"
        }],
        "passes":[{
            "id":"tint",
            "stage":"post",
            "inputs":["scene"],
            "output":"tinted",
            "params":[1.0,1.0,1.0,0.0],
            "source":"return p.color * p.params.rgb;"
        }]
    })).unwrap();
    graph.check_project(&p).unwrap();
    let mat_src=graph.apply_materials("// authored surface evaluation");
    assert!(mat_src.contains("f.material_params[0]"),"{mat_src}");
    assert!(!mat_src.contains("0.25"),"params must come from Frame uniform, not baked literals");
    let pass_src=graph.passes[0].wgsl(0);
    assert!(pass_src.contains("f.pass_params[0]"),"{pass_src}");
    assert!(!pass_src.contains("vec4f(1.0"),"pass params must come from Frame uniform");

    p.game.gpu=Some(graph.clone());
    assert_ne!(p.simulation_id(),no_gpu_sim);
    let mut p2=p.clone();
    p2.game.gpu.as_mut().unwrap().materials[0].id="pulse2".into();
    assert_ne!(p2.simulation_id(),p.simulation_id());

    let src=r#"return {step(f){
        if(f.tick===1)return {materials:{pulse:[1,2,3,4]},passes:{tint:[0.5,0.25,0,1]}}
        if(f.tick===2)return {materials:{pulse:[3,4,5,6]},passes:{tint:[1.5,0.75,0,1]}}
        if(f.tick===3)return {materials:{pulse:null}}
        return {}
    }}"#;
    p.scripts.insert(p.game.rules.clone(),src.into());
    let mut r=Run::new(&p,&cook_rules(src).unwrap(),119,0).unwrap();
    r.step().unwrap();
    assert_eq!(r.state.material_param("pulse",[0.25,0.5,0.75,1.0],1.),[1.,2.,3.,4.]);
    assert_eq!(r.state.pass_param("tint",[1.,1.,1.,0.],1.),[0.5,0.25,0.,1.]);
    r.step().unwrap();
    assert_eq!(r.state.material_param("pulse",[0.25,0.5,0.75,1.0],0.5),[2.,3.,4.,5.]);
    assert_eq!(r.state.pass_param("tint",[1.,1.,1.,0.],0.5),[1.,0.5,0.,1.]);
    let saved=r.recording();
    r.step().unwrap();
    assert_eq!(r.state.material_param("pulse",[0.25,0.5,0.75,1.0],1.),[0.25,0.5,0.75,1.0]);
    let end=r.state.digest();
    r.seek(0).unwrap();r.advance(3).unwrap();assert_eq!(r.state.digest(),end);
    r.restore(&saved).unwrap();r.step().unwrap();assert_eq!(r.state.digest(),end);

    // Unknown GPU IDs and out-of-range values fail atomically.
    for bad in [
        "{materials:{unknown:[1,2,3,4]}}",
        "{passes:{unknown:[1,2,3,4]}}",
        "{materials:{pulse:[2000000,0,0,0]}}",
    ]{
        let mut bp=p.clone();
        let bsrc=format!("return {{step(){{return {bad}}}}}");
        bp.scripts.insert(bp.game.rules.clone(),bsrc.clone());
        let mut br=Run::new(&bp,&cook_rules(&bsrc).unwrap(),119,0).unwrap();
        let d=br.state.digest();
        assert!(br.step().is_err(),"expected error for {bad}");
        assert_eq!(br.state.digest(),d);
    }
 }
 #[test]fn runtime_decals_spawn_update_expire_attach_evict_and_replay(){
    let mut r=start(r##"return {step(f){
        if(f.tick===1)return {decals:{spawn:[
            {translation:[1,0,2],size:[2,1,2],color:"#ff8000",ttlTicks:4,fadeTicks:2,shape:"disc"},
            {id:"scorch",translation:[0,0.5,0],size:[1,0.5,1],color:[0.1,0.2,0.3],attach:"mover",roughness:0.8}
        ]}}
        if(f.tick===2)return {decals:{set:{scorch:{opacity:0.6,roughness:null,translation:[0.5,0.5,0]}}}}
        if(f.tick===6)return {decals:{remove:["scorch"]}}
        if(f.tick===7)return {decals:{spawn:[{id:"temp",size:[1,1,1]}]}}
        if(f.tick===8)return {decals:{clear:true}}
        return {}
    }}"##);
    r.step().unwrap();
    {
        let dec=&r.state.play.as_ref().unwrap().decals;
        assert_eq!(dec.items.len(),2);
        assert!(dec.items.contains_key("_d0"));
        assert!(dec.items.contains_key("scorch"));
        assert_eq!(dec.items["_d0"].born_tick,1);
        assert_eq!(dec.items["_d0"].shape,"disc");
        assert_eq!(dec.items["scorch"].attach.as_deref(),Some("mover"));
    }
    r.step().unwrap();
    {
        let s=&r.state.play.as_ref().unwrap().decals.items["scorch"];
        assert_eq!(s.opacity,0.6);
        assert_eq!(s.roughness,None);
        assert_eq!(s.translation,[0.5,0.5,0.]);
    }
    // At tick 4 (born_tick=1, ttl=4 => expires at tick 5), _d0 is still alive.
    let before=r.state.play.as_ref().unwrap().decals.clone();
    r.advance(2).unwrap();
    assert!(r.state.play.as_ref().unwrap().decals.items.shares(&before.items));
    assert!(r.state.play.as_ref().unwrap().decals.items.contains_key("_d0"));
    // At tick 5, _d0 expires deterministically.
    r.step().unwrap();
    assert!(before.items.contains_key("_d0"));
    assert!(!r.state.play.as_ref().unwrap().decals.items.contains_key("_d0"));
    assert!(r.state.play.as_ref().unwrap().decals.items.contains_key("scorch"));
    // Tick 6 removes scorch; tick 7 spawns temp; tick 8 clears while keeping monotonic serial.
    r.step().unwrap();
    assert!(r.state.play.as_ref().unwrap().decals.items.is_empty());
    let saved=r.recording();
    r.advance(2).unwrap();
    assert!(r.state.play.as_ref().unwrap().decals.items.is_empty());
    assert!(r.state.play.as_ref().unwrap().decals.serial>=3);
    let end=r.state.digest();
    r.seek(0).unwrap();r.advance(8).unwrap();assert_eq!(r.state.digest(),end);
    r.restore(&saved).unwrap();r.advance(2).unwrap();assert_eq!(r.state.digest(),end);

    // Ring eviction past MAX_RUNTIME_DECALS (2048) evicts oldest deterministically.
    let mut ring=start(r#"return {step(f){
        const batch=[]
        for(let i=0;i<64;i++){batch.push({translation:[f.tick,0,i],size:[1,1,1]})}
        return {decals:{spawn:batch}}
    }}"#);
    ring.advance(33).unwrap(); // 2112 spawned -> 2048 retained, oldest 64 (_d0.._d63) evicted!
    let dec=&ring.state.play.as_ref().unwrap().decals;
    assert_eq!(dec.items.len(),MAX_RUNTIME_DECALS);
    assert_eq!(dec.serial,2112);
    assert!(!dec.items.contains_key("_d0"));
    assert!(!dec.items.contains_key("_d63"));
    assert!(dec.items.contains_key("_d64"));
    assert!(dec.items.contains_key("_d2111"));
    let ring_digest=ring.state.digest();
    ring.seek(0).unwrap();ring.advance(33).unwrap();
    assert_eq!(ring.state.digest(),ring_digest);

    // Atomic validation errors.
    for bad in [
        "{decals:{spawn:[{size:[0,1,1]}]}}",
        "{decals:{spawn:[{size:[1,1,1],shape:'star'}]}}",
        "{decals:{spawn:[{size:[1,1,1],attach:'nobody'}]}}",
        "{decals:{spawn:[{size:[1,1,1],bone:'Chest'}]}}",
        "{decals:{spawn:[{size:[1,1,1],targetOnly:true}]}}",
        "{decals:{spawn:[{size:[1,1,1],localSpace:true}]}}",
        "{decals:{spawn:[{size:[1,1,1],ttlTicks:0}]}}",
        "{decals:{set:{missing:{opacity:0.5}}}}",
        "{decals:{spawn:Array.from({length:4097},()=>({size:[1,1,1]}))}}",
    ]{
        let mut t=start(&format!("return {{step(){{return {bad}}}}}"));
        let d=t.state.digest();
        assert!(t.step().is_err(),"expected error for {bad}");
        assert_eq!(t.state.digest(),d);
    }

    // Bone-attached, targetOnly, and localSpace runtime decals round-trip and replay bit-for-bit.
    let mut skinned=start(r##"return {step(f){
        if(f.tick===1)return {decals:{spawn:[
            {id:"char",translation:[0,0.1,0],size:[0.4,0.2,0.4],color:"#220808",attach:"mover",bone:"Chest",targetOnly:true,localSpace:true}
        ]}}
        if(f.tick===2)return {decals:{set:{char:{bone:null,localSpace:false}}}}
        return {}
    }}"##);
    skinned.step().unwrap();
    let ch=&skinned.state.play.as_ref().unwrap().decals.items["char"];
    assert_eq!(ch.bone.as_deref(),Some("Chest"));
    assert!(ch.target_only && ch.local_space);
    let snap=skinned.recording();
    skinned.step().unwrap();
    let ch2=&skinned.state.play.as_ref().unwrap().decals.items["char"];
    assert!(ch2.bone.is_none() && ch2.target_only && !ch2.local_space);
    let dig=skinned.state.digest();
    skinned.restore(&snap).unwrap();skinned.step().unwrap();
    assert_eq!(skinned.state.digest(),dig);
 }
 #[test]fn scripted_runtime_joints_break_events_and_collision_filter_replay(){
    let mut p=crate::fixtures::example();
    p.scene.entities.push(crate::Entity{
        id:"pin".into(),name:"Pin".into(),tags:vec![],parent:None,
        components:crate::Components{
            transform:crate::Transform{translation:[0.,4.,0.],..Default::default()},
            body:Some(crate::Body{kind:crate::BodyKind::Static,shape:crate::Shape::Sphere{radius:0.05},..Default::default()}),
            ..Default::default()
        }
    });
    p.scene.entities.push(crate::Entity{
        id:"bob".into(),name:"Bob".into(),tags:vec![],parent:None,
        components:crate::Components{
            transform:crate::Transform{translation:[0.,3.5,0.],..Default::default()},
            body:Some(crate::Body{kind:crate::BodyKind::Dynamic,mass:5.,shape:crate::Shape::Sphere{radius:0.15},..Default::default()}),
            ..Default::default()
        }
    });
    p.game.rules="game".into();
    p.kits.clear();p.game.requirements.clear();
    let src=r#"return {step(f){
        const s={...(f.state||{})}
        if(f.jointBreaks&&f.jointBreaks.length){s.broke=(s.broke||0)+f.jointBreaks.length}
        if(f.tick===1){
            return {
                state:s,
                joints:{cord:{a:"bob",b:"pin",anchorA:[0,0.5,0],anchorB:[0,0,0],breakForce:25,kind:{type:"ball"}}},
                actors:{bob:{actions:[{type:"collisionFilter",value:{group:9}}]}}
            }
        }
        return {state:s}
    }}"#;
    p.scripts.insert("game".into(),src.into());
    p.game.play=Some(serde_json::from_value(json!({"physics":{"gravity":[0,-9.81,0]}})).unwrap());
    let mut r=Run::new(&p,&cook_rules(src).unwrap(),1,0).unwrap();
    r.advance(20).unwrap();
    assert!(r.events.iter().any(|e|e.kind=="joint.break"),"expected joint.break event in run.events");
    assert_eq!(r.state.play.as_ref().unwrap().state["broke"],json!(1));
    assert_eq!(r.state.play.as_ref().unwrap().physics.body("bob").unwrap().group,9);
    let dig=r.state.digest();
    r.seek(0).unwrap();r.advance(20).unwrap();
    assert_eq!(r.state.digest(),dig);
 }
 #[test]fn render_targets_runtime_interpolation_refresh_and_replay(){
    let src=r#"return {step(f){
        if(f.tick===1)return {renderTargets:{cctv:{eye:[10,4,0],target:[0,2,0],fov:40,roll:0.2,exposure:2.0,every:0,refresh:true}}}
        if(f.tick===2)return {renderTargets:{cctv:{eye:[20,6,0],target:[0,4,0],fov:20,roll:0.4,cut:false}}}
        if(f.tick===3)return {renderTargets:{cctv:{eye:[0,1,0],cut:true,active:false}}}
        return {}
    }}"#;
    let mut p=crate::fixtures::example();
    p.game.play=Some(Play::default());p.game.terrain=Some(Terrain::default());
    p.kits.clear();p.game.requirements.clear();
    p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,"entities":[
        {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
        {"id":"cctv","name":"CCTV","components":{
            "Transform":{"translation":[0,4,0]},
            "RenderTarget":{"target":[0,0,0],"fov":60,"roll":0,"exposure":1.0,"every":1}
        }}
    ]})).unwrap();
    p.scripts.insert(p.game.rules.clone(),src.into());
    let mut r=Run::new(&p,&cook_rules(src).unwrap(),42,0).unwrap();
    // Initialized from scene Transform + RenderTarget defaults.
    let init=r.state.play.as_ref().unwrap().render_targets(1.0);
    assert_eq!(init["cctv"].eye,[0.,4.,0.]);
    assert_eq!(init["cctv"].fov,60.);
    assert_eq!(init["cctv"].refresh_serial,0);

    // Tick 1 updates eye/target/fov/roll/exposure/every and increments refresh_serial.
    r.advance(1).unwrap();
    let mid1=r.state.play.as_ref().unwrap().render_targets(0.5);
    assert!((mid1["cctv"].eye[0]-5.).abs()<1e-5);
    assert!((mid1["cctv"].fov-50.).abs()<1e-5);
    assert_eq!(mid1["cctv"].refresh_serial,1);
    assert_eq!(mid1["cctv"].every,0);

    // Tick 2 smoothly interpolates from tick 1 to tick 2 at alpha=0.5.
    r.advance(1).unwrap();
    let mid2=r.state.play.as_ref().unwrap().render_targets(0.5);
    assert!((mid2["cctv"].eye[0]-15.).abs()<1e-5);
    assert!((mid2["cctv"].eye[1]-5.).abs()<1e-5);
    assert!((mid2["cctv"].target[1]-3.).abs()<1e-5);
    assert!((mid2["cctv"].fov-30.).abs()<1e-5);
    assert!((mid2["cctv"].roll-0.3).abs()<1e-5);
    assert!((mid2["cctv"].exposure-2.0).abs()<1e-5);
    assert_eq!(mid2["cctv"].refresh_serial,1);

    // Tick 3 with cut=true snaps without interpolation and sets active=false.
    let saved=r.recording();
    r.advance(1).unwrap();
    let mid3=r.state.play.as_ref().unwrap().render_targets(0.25);
    assert_eq!(mid3["cctv"].eye,[0.,1.,0.]);
    assert!(mid3["cctv"].cut);
    assert!(!mid3["cctv"].active);
    let end_digest=r.state.digest();
    r.restore(&saved).unwrap();
    r.advance(1).unwrap();
    assert_eq!(r.state.digest(),end_digest);

    // Bad renderTargets edits fail atomically with clear paths.
    for bad_src in [
        "return {step(){return {renderTargets:{missing:{fov:30}}}}}",
        "return {step(){return {renderTargets:{cctv:{fov:2}}}}}",
        "return {step(){return {renderTargets:{cctv:{exposure:0}}}}}",
        "return {step(){return {renderTargets:{cctv:{every:99}}}}}",
    ]{
        let mut bad_p=p.clone();
        bad_p.scripts.insert(bad_p.game.rules.clone(),bad_src.into());
        let mut bad_r=Run::new(&bad_p,&cook_rules(bad_src).unwrap(),42,0).unwrap();
        assert!(bad_r.advance(1).is_err(),"expected error for {bad_src}");
    }
 }
 #[test]fn unconstrained_lifts_arcade_caps_while_web_profile_enforces_guardrails(){
    // 1. Play::validate accepts >32 KiB play.state/ui/controls/audio by default; web profile enforces them.
    let big_play=Play{
        state:json!({"blob":"a".repeat(40*1024)}),
        ui:json!({"blob":"b".repeat(40*1024)}),
        controls:json!({"blob":"c".repeat(40*1024)}),
        audio:json!({"music":{"preset":"d".repeat(40*1024)}}),
        ..Default::default()
    };
    big_play.validate().unwrap();
    let web_budgets=crate::ResolvedBudgets::web();
    assert!(big_play.validate_with_budgets(&web_budgets).unwrap_err().contains("up to 32 KiB"));
    let non_obj_play=Play{state:json!([]),..Default::default()};
    assert!(non_obj_play.validate().is_err());

    let web_cfg=||Some(crate::Budgets{profile:Some("web".into()),..Default::default()});

    // 2. Runtime state (>64 KiB) and ui (>32 KiB) succeed when unconstrained and fail on web profile.
    let state_ui_src=r#"return {step(){return {state:{blob:"x".repeat(80000)},ui:{blob:"y".repeat(40000)}}}}"#;
    let mut r_unconstrained=start(state_ui_src);
    r_unconstrained.step().unwrap();
    assert_eq!(r_unconstrained.state.play.as_ref().unwrap().state["blob"].as_str().unwrap().len(),80000);
    assert_eq!(r_unconstrained.state.play.as_ref().unwrap().ui["blob"].as_str().unwrap().len(),40000);

    for (src,expect) in [
        (r#"return {step(){return {state:{blob:"x".repeat(80000)}}}}"#,"up to 64 KiB"),
        (r#"return {step(){return {ui:{blob:"y".repeat(40000)}}}}"#,"ui must be an object up to 32 KiB"),
    ]{
        let mut p=fixtures::example();
        p.game.budgets=web_cfg();
        p.game.play=Some(Play::default());p.game.terrain=Some(Terrain::default());
        p.kits.clear();p.game.requirements.clear();
        p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,"entities":[
            {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
            {"id":"mover","name":"Actor","components":{"Driver":{}}}
        ]})).unwrap();
        p.scripts.insert(p.game.rules.clone(),src.into());
        let mut r=Run::new(&p,&cook_rules(src).unwrap(),119,0).unwrap();
        let err=r.step().unwrap_err();
        assert!(err.contains(expect),"{err}");
    }

    // 3. >1024 contacts in a tick (47 coincident dynamic sensors = 1,081 pairs).
    let contact_project=|budgets:Option<crate::Budgets>|{
        let mut p=fixtures::example();
        p.game.budgets=budgets;
        p.game.play=Some(serde_json::from_value(json!({"physics":{"gravity":[0,0,0],"substeps":1,"iterations":1}})).unwrap());
        p.game.terrain=Some(Terrain::default());
        p.kits.clear();p.game.requirements.clear();
        let mut entities=vec![json!({"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}})];
        for i in 0..47{
            entities.push(json!({"id":format!("s{i}"),"name":"Sensor","components":{
                "Transform":{"translation":[0,2,0]},
                "Body":{"kind":"dynamic","sensor":true,"terrain":false,"shape":{"type":"sphere","radius":1}}
            }}));
        }
        p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,"entities":entities})).unwrap();
        let src="return {step(f){return {state:{count:f.contacts.length}}}}";
        p.scripts.insert(p.game.rules.clone(),src.into());
        Run::new(&p,&cook_rules(src).unwrap(),119,0).unwrap()
    };
    let mut rc_ok=contact_project(None);
    rc_ok.advance(2).unwrap();
    assert_eq!(rc_ok.state.play.as_ref().unwrap().state["count"],1081);
    let mut rc_web=contact_project(web_cfg());
    rc_web.advance(2).unwrap();
    assert_eq!(rc_web.state.play.as_ref().unwrap().state["count"],1081);

    // 4. >256 joint changes in a tick (270 named rope joints).
    let joint_project=|budgets:Option<crate::Budgets>|{
        let mut p=fixtures::example();
        p.game.budgets=budgets;
        let joints=(0..270).map(|i|json!({"id":format!("j{i}"),"a":"mover","b":"anchor","kind":{"type":"rope","length":5}})).collect::<Vec<_>>();
        p.game.play=Some(serde_json::from_value(json!({"physics":{"gravity":[0,0,0],"substeps":1,"iterations":1,"joints":joints}})).unwrap());
        p.game.terrain=Some(Terrain::default());
        p.kits.clear();p.game.requirements.clear();
        let body=|kind:&str|json!({"kind":kind,"terrain":false,"shape":{"type":"sphere","radius":0.25}});
        p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,"entities":[
            {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
            {"id":"mover","name":"Mover","components":{"Transform":{"translation":[1,2,0]},"Driver":{},"Body":body("dynamic")}},
            {"id":"anchor","name":"Anchor","components":{"Transform":{"translation":[0,2,0]},"Body":body("static")}}
        ]})).unwrap();
        let src=r#"return {step(){const joints={};for(let i=0;i<270;i++)joints["j"+i]={length:6};return {joints}}}"#;
        p.scripts.insert(p.game.rules.clone(),src.into());
        Run::new(&p,&cook_rules(src).unwrap(),119,0).unwrap()
    };
    joint_project(None).step().unwrap();
    let jerr=joint_project(web_cfg()).step().unwrap_err();
    assert!(jerr.contains("256 joint changes"),"{jerr}");

    // 5. >64 queries and >512 hits in a tick (10 static sensors x 70 queries = 700 hits).
    let query_project=|count:usize,budgets:Option<crate::Budgets>|{
        let mut p=fixtures::example();
        p.game.budgets=budgets;
        p.game.play=Some(serde_json::from_value(json!({"physics":{"gravity":[0,0,0],"substeps":1,"iterations":1}})).unwrap());
        p.game.terrain=Some(Terrain::default());
        p.kits.clear();p.game.requirements.clear();
        let mut entities=vec![json!({"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}})];
        for i in 0..10{
            entities.push(json!({"id":format!("t{i}"),"name":"Target","components":{
                "Transform":{"translation":[0,1,0]},
                "Body":{"kind":"static","sensor":true,"terrain":false,"shape":{"type":"sphere","radius":1}}
            }}));
        }
        p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,"entities":entities})).unwrap();
        let src=format!(r#"return {{step(f){{const queries={{}};for(let i=0;i<{count};i++)queries["q"+i]={{type:"overlap",translation:[0,1,0],shape:{{type:"sphere",radius:1}},filter:{{sensors:true,terrain:false,limit:16}}}};return {{queries,state:{{prev:f.hits?Object.keys(f.hits).length:0}}}}}}}}"#);
        p.scripts.insert(p.game.rules.clone(),src.clone());
        Run::new(&p,&cook_rules(&src).unwrap(),119,0).unwrap()
    };
    let mut rq_ok=query_project(70,None);
    rq_ok.advance(2).unwrap();
    assert_eq!(rq_ok.state.play.as_ref().unwrap().state["prev"],70);
    let qerr=query_project(65,web_cfg()).step().unwrap_err();
    assert!(qerr.contains("simulation.queries")&&qerr.contains("limit 64"),"{qerr}");
    let herr=query_project(60,web_cfg()).step().unwrap_err();
    assert!(herr.contains("512 hits"),"{herr}");
 }
 /// A crate falls into nothing for 160 s, with a lamp under it and a camera beside it.
 #[test]fn an_actor_that_falls_out_of_the_world_never_stops_the_game(){
    let src=r#"return {step(f){const [x,y,z]=f.actors.crate.translation;return {camera:{eye:[x,y+4,z+7],target:[x,y,z],fov:45}}}}"#;
    let mut p=fixtures::example();
    p.game.play=Some(serde_json::from_value(json!({"sdk":{"version":1,"sceneGraph":true}})).unwrap());
    p.game.terrain=Some(Terrain::default());
    p.kits.clear();p.game.requirements.clear();
    p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,"entities":[
        {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
        {"id":"crate","name":"Crate","components":{"Transform":{"translation":[0,2,0]},"Driver":{},
            "Body":{"kind":"dynamic","terrain":false,"shape":{"type":"box","halfExtents":[0.5,0.5,0.5]}}}},
        {"id":"lamp","name":"Lamp","parent":"crate","components":{"Transform":{"translation":[0,-2,0]}}}]})).unwrap();
    p.scripts.insert(p.game.rules.clone(),src.into());
    let code=cook_rules(&crate::sdk::link(&p,src).unwrap()).unwrap();
    let start=||Run::new(&p,&code,20000,0).unwrap();
    let mut r=start();
    let mut digests=BTreeMap::new();
    let warned=|r:&Run|r.budget_telemetry()["warnings"].to_string().contains("crate left the world");
    while r.state.tick<160*crate::HZ{
        r.advance(60).unwrap_or_else(|e|panic!("after tick {}: {e}",r.state.tick));
        digests.insert(r.state.tick,r.state.digest());
        assert!(r.state.tick>600||!warned(&r));
    }
    let game=r.state.play.as_ref().unwrap();
    let (fallen,lamp)=(&game.poses["crate"],&game.poses["lamp"]);
    assert!((-100_000.0..=-99_000.).contains(&fallen.translation[1]),"{:?}",fallen.translation);
    assert!((fallen.translation[1]-2.-lamp.translation[1]).abs()<0.02);
    assert!(game.physics.pose("crate").unwrap().sleeping&&warned(&r));
    let (record,kept)=(r.recording(),r.keep().unwrap().pack("build"));
    let mut other=start();
    assert_eq!(other.open(&record,&kept,"build"),Ok(true));
    r.advance(60).unwrap();other.advance(60).unwrap();
    assert_eq!(r.state.digest(),other.state.digest());
    for tick in [9000,9540,60]{
        r.seek(tick).unwrap();
        assert_eq!(r.state.digest(),digests[&tick],"tick {tick}");
    }
 }
}
