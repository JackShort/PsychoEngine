//! Interpolated world-space poses for scripted scenes.
use crate::*;
use serde::{Deserialize, Serialize};
use serde_json::{json,Value};
use std::collections::BTreeMap;
#[path="camera_arm.rs"]
mod camera_arm;
pub use camera_arm::CameraArm;
mod haptics;
mod seats;
pub mod xr;
pub use seats::{SeatView,MAX_VIEWS};
pub use haptics::{Hand,MAX_LOCAL_SEATS,MAX_RUMBLES,MAX_RUMBLE_TICKS};
pub use xr::{ReferenceSpace,XrController,XrHand,XrPose,XrState};

fn all_sections()->u32{u32::MAX}
fn is_all_sections(v:&u32)->bool{*v==u32::MAX}

#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct Presentation{
 #[serde(default,skip_serializing_if="Option::is_none")] pub light:Option<Light>,
 #[serde(default,skip_serializing_if="Option::is_none")] pub emitter:Option<illumination::Emission>,
 #[serde(default,skip_serializing_if="Option::is_none")] pub animation:Option<crate::visual::Animation>,
 pub translation:[f32;3],pub rotation:[f32;4],pub scale:[f32;3],pub visible:bool,
 #[serde(default="all_sections",skip_serializing_if="is_all_sections")] pub section_mask:u32,
 pub clip:Option<String>,pub seconds:f32,pub tint:[f32;3],pub emission:f32,pub opacity:f32,
}
impl Default for Presentation{
 fn default()->Self{Self{light:None,emitter:None,animation:None,translation:[0.;3],rotation:[0.,0.,0.,1.],scale:[1.;3],visible:true,section_mask:u32::MAX,clip:None,seconds:0.,tint:[1.;3],emission:1.,opacity:1.}}
}
impl State {
 pub fn presentation(&self,id:&str,alpha:f32)->Option<Presentation>{
    let frame=self.host()?;
    let current=frame.poses.get(id)?;
    let mut pose=current.sample(frame.previous.get(id).unwrap_or(current),alpha.clamp(0.,1.));
    pose.visible&=frame.physics.pose(id).is_none_or(|b|b.enabled);
    Some(pose)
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
    #[serde(skip_serializing_if="BTreeMap::is_empty")]pub plugins:BTreeMap<String,crate::plugins::Plugin>,
    #[serde(skip_serializing_if="BTreeMap::is_empty")]pub plugin_budgets:BTreeMap<String,crate::plugins::simulation::FuelBudget>,
    #[serde(skip_serializing_if="BTreeMap::is_empty")]pub plugin_inputs:BTreeMap<String,crate::plugins::simulation::config::Input>,
    #[serde(skip_serializing_if="BTreeMap::is_empty")]pub extension_requirements:BTreeMap<String,crate::plugins::Requirement>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub bindings:BTreeMap<String,crate::plugins::simulation::Attachments>,
    #[serde(skip_serializing_if="Option::is_none")]pub npc:Option<crate::npc::Config>,
    #[serde(skip_serializing_if="Option::is_none")]pub sdk:Option<crate::sdk::Config>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub params:BTreeMap<String,crate::params::ParamSpec>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub triggers:BTreeMap<String,crate::params::TriggerSpec>,
    pub state:Value,
    pub ui:Value,pub controls:Value,pub audio:Value,
    /// Authored animation graphs that an actor binds with `animation.graph`.
    #[serde(skip_serializing_if="crate::visual::graph::Library::is_empty")]pub animation:crate::visual::graph::Library,
    pub physics:PhysicsConfig,
    #[serde(default,skip_serializing_if="Option::is_none")]pub network:Option<crate::network_view::NetworkConfig>,
    /// Runtime-only projection from the checked cell directory.
    #[serde(skip)] pub cell_solids:crate::levels::window::Solids,
}
impl Play {
    pub fn validate(&self)->Result<()>{
        self.physics.validate()?;
        if let Some(cfg)=&self.navigation{cfg.validate()?}
        crate::audio::validate_play(self)?;
        crate::audio::EventBank::compile(&self.audio)?;
        self.animation.validate()?;
        if let Some(npc)=&self.npc{npc.validate()?}
        if let Some(net)=&self.network{net.validate()?}
        crate::params::validate_specs(&self.params,&self.triggers)?;
        for (k,v) in [("state",&self.state),("ui",&self.ui),("controls",&self.controls),("audio",&self.audio)]{
            let kib=if k=="audio"&&v.get("graphs").is_some(){128}else{32};
            if !v.is_null()&&(!v.is_object()||v.to_string().len()>kib*1024){return Err(format!("play.{k} must be an object up to {kib} KiB"))}
        }
        Ok(())
    }
}
#[derive(Clone,Debug,Default)]
pub struct SceneHierarchy{
    pub enabled:bool,
    /// child_id -> parent_id
    pub parents:BTreeMap<String,String>,
    /// parent_id -> ordered direct child IDs in stable authored scene order
    pub children:BTreeMap<String,Vec<String>>,
    /// entity_id -> authored name
    pub names:BTreeMap<String,String>,
    /// entity_id -> authored tags
    pub tags:BTreeMap<String,Vec<String>>,
    /// child_id -> authored initial parent-relative local Transform
    pub initial_locals:BTreeMap<String,Transform>,
    /// Topological order (parents strictly before children) over stage actors
    pub order:Vec<String>,
}
impl SceneHierarchy{
    pub fn from_project(p:&Project,actor_ids:&std::collections::BTreeSet<String>)->Self{
        Self::from_entities(p.uses_scene_graph(), &p.scene.entities, actor_ids)
    }
    pub(crate) fn from_entities(enabled:bool,entities:&[Entity],actor_ids:&std::collections::BTreeSet<String>)->Self{
        let mut parents=BTreeMap::new();
        let mut children=BTreeMap::<String,Vec<String>>::new();
        let mut names=BTreeMap::new();
        let mut tags=BTreeMap::new();
        let mut initial_locals=BTreeMap::new();
        for e in entities{
            if !actor_ids.contains(&e.id){continue}
            names.insert(e.id.clone(),e.name.clone());
            tags.insert(e.id.clone(),e.tags.clone());
            if let Some(pid)=&e.parent{
                if actor_ids.contains(pid){
                    parents.insert(e.id.clone(),pid.clone());
                    children.entry(pid.clone()).or_default().push(e.id.clone());
                    let mut tr=e.components.transform.clone();
                    tr.rotation=Quat::from_array(tr.rotation).normalize().to_array();
                    initial_locals.insert(e.id.clone(),tr);
                }
            }
        }
        let mut order=Vec::with_capacity(actor_ids.len());
        let mut visited=std::collections::BTreeSet::new();
        fn visit(id:&str,children:&BTreeMap<String,Vec<String>>,visited:&mut std::collections::BTreeSet<String>,order:&mut Vec<String>){
            if !visited.insert(id.to_string()){return}
            order.push(id.to_string());
            if let Some(kids)=children.get(id){
                for kid in kids{visit(kid,children,visited,order);}
            }
        }
        for e in entities{
            if actor_ids.contains(&e.id)&&!parents.contains_key(&e.id){
                visit(&e.id,&children,&mut visited,&mut order);
            }
        }
        for id in actor_ids{
            if !visited.contains(id){visit(id,&children,&mut visited,&mut order);}
        }
        Self{enabled,parents,children,names,tags,initial_locals,order}
    }
    pub fn is_descendant_of(&self,id:&str,ancestor:&str)->bool{
        let mut cur=id;
        for _ in 0..32{
            let Some(p)=self.parents.get(cur) else {return false};
            if p==ancestor{return true}
            cur=p;
        }
        false
    }
    pub fn ancestors(&self,id:&str)->Vec<String>{
        let mut out=Vec::new();
        let mut cur=id;
        for _ in 0..32{
            let Some(p)=self.parents.get(cur) else {break};
            out.push(p.clone());
            cur=p;
        }
        out
    }
    pub fn descendants(&self,id:&str,max_depth:Option<usize>)->Vec<(String,usize)>{
        let limit=max_depth.unwrap_or(32).min(32);
        let mut out=Vec::new();
        fn walk(h:&SceneHierarchy,cur:&str,depth:usize,limit:usize,out:&mut Vec<(String,usize)>){
            if depth>=limit{return}
            if let Some(kids)=h.children.get(cur){
                for kid in kids{
                    out.push((kid.clone(),depth+1));
                    walk(h,kid,depth+1,limit,out);
                }
            }
        }
        walk(self,id,0,limit,&mut out);
        out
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
fn world_to_local_transform(parent:&Presentation,wt:[f32;3],wq:[f32;4],ws:[f32;3])->Transform{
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
    scene_graph_actor_ids_for(p.uses_scene_graph(), &p.scene.entities)
}
pub(crate) fn scene_graph_actor_ids_for(sg:bool,entities:&[Entity])->std::collections::BTreeSet<String>{
    let mut parents_with_children=std::collections::BTreeSet::new();
    if sg{
        for e in entities{
            if let Some(pid)=&e.parent{parents_with_children.insert(pid.as_str());}
        }
    }
    entities.iter().filter_map(|e|{
        let c=&e.components;
        let include=c.driver.is_some()||c.body.is_some()||!c.extensions.is_empty()
            ||(sg&&(e.parent.is_some()||parents_with_children.contains(e.id.as_str())));
        include.then(||e.id.clone())
    }).collect()
}

#[derive(Clone,Debug)]
pub struct WorldEmitterSpec{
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
fn hex_to_linear(s:&str)->[f32;3]{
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
impl WorldEmitterSpec{
    fn from_project(p:&Project,actor_ids:&std::collections::BTreeSet<String>)->Vec<Self>{
        Self::from_entities(p.game.terrain(), &p.scene.entities, actor_ids)
    }
    pub(crate) fn from_entities(terrain:&Terrain,entities:&[Entity],actor_ids:&std::collections::BTreeSet<String>)->Vec<Self>{
        let has_world = entities.iter().any(|e| {
            e.components
                .emitter
                .as_ref()
                .and_then(|em| em.simulation.as_ref())
                .is_some_and(|cfg| cfg.space == crate::particles::Space::World)
        });
        if !has_world {
            return vec![];
        }
        let by_id: BTreeMap<&str, &Entity> = entities.iter().map(|e| (e.id.as_str(), e)).collect();
        fn world_mat(terrain: &Terrain, by_id: &BTreeMap<&str, &Entity>, e: &Entity) -> glam::Mat4 {
            let t = &e.components.transform;
            let mut pos = Vec3::from_array(t.translation);
            if e.parent.is_none() {
                pos.y += terrain.height(pos.x, pos.z);
            }
            let q = Quat::from_array(t.rotation);
            let q = if q.is_finite() && q.length_squared() > 1e-8 { q.normalize() } else { Quat::IDENTITY };
            let m = glam::Mat4::from_scale_rotation_translation(Vec3::from_array(t.scale), q, pos);
            if let Some(parent) = e.parent.as_deref().and_then(|id| by_id.get(id).copied()) {
                world_mat(terrain, by_id, parent) * m
            } else {
                m
            }
        }
        entities.iter().filter_map(|e|{
            let emitter=e.components.emitter.as_ref()?;
            let config=emitter.simulation.as_ref()?;
            if config.space!=crate::particles::Space::World{return None}
            let world_m=world_mat(terrain, &by_id, e);
            let (static_pos,static_rot)=decompose_pos_rot(world_m);
            let (mount_actor,direct,local)=if actor_ids.contains(&e.id){
                (Some(e.id.clone()),true,glam::Mat4::IDENTITY)
            }else{
                let mut cur=e.parent.as_deref();
                let mut found=None;
                for _ in 0..32{
                    let Some(pid)=cur else{break};
                    let Some(anc)=by_id.get(pid).copied() else{break};
                    if actor_ids.contains(&anc.id){
                        let local=world_mat(terrain, &by_id, anc).inverse()*world_m;
                        found=Some((Some(anc.id.clone()),false,local));
                        break;
                    }
                    cur=anc.parent.as_deref();
                }
                found.unwrap_or((None,false,glam::Mat4::IDENTITY))
            };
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
        }).collect()
    }
}

#[derive(Clone,Debug)]
pub struct Stage{
    pub subjects:Vec<crate::visual::ensemble::Placement>,
    pub walk:Result<Option<std::sync::Arc<crate::navigation::walk::Mesh>>>,
    pub level:Option<crate::levels::Context>,
    pub plugins:Result<crate::plugins::Plan>,
    pub audio:crate::audio::Sources,
    pub sound_bank:Result<crate::audio::EventBank>,
    pub npc:Option<crate::npc::Plan>,
    pub weather:crate::climate::Weather,
    pub atmosphere:crate::climate::Atmosphere,
    pub day_cycle:f32,
    pub plan:Option<crate::sdk::Plan>,
    pub hierarchy:SceneHierarchy,
    pub timelines:crate::visual::Timelines,
    pub param_specs:BTreeMap<String,crate::params::ParamSpec>,
    pub trigger_specs:BTreeMap<String,crate::params::TriggerSpec>,
    pub terrain:Terrain,pub water_y:f32,pub actors:BTreeMap<String,Driver>,
    pub world_id:String,
    pub actor_tags:BTreeMap<String,Vec<String>>,
    pub budgets:crate::ResolvedBudgets,
    pub world_emitters:Vec<WorldEmitterSpec>,
    /// Evaluable models of the actors linked to physics ragdolls.
    pub(crate) ragdoll_models:Result<crate::physics::animated::Models>,
}
impl Stage{
    pub fn from_project(p:&Project)->Self{
        let actor_ids=scene_graph_actor_ids(p);
        let mut actor_tags=BTreeMap::new();
        let actors=p.scene.entities.iter().filter_map(|e|{
            if !actor_ids.contains(&e.id){return None}
            let c=&e.components;
            let driver=c.driver.clone().unwrap_or_default();
            actor_tags.insert(e.id.clone(),e.tags.clone());
            Some((e.id.clone(),driver))
        }).collect();
        let world_emitters=WorldEmitterSpec::from_project(p,&actor_ids);
        let hierarchy=SceneHierarchy::from_project(p,&actor_ids);
        let plugins=crate::plugins::Plan::from_project(p);
        let subjects=if p.game.passive.is_some() && plugins.is_ok(){
            crate::visual::ensemble::placements(p).unwrap_or_default()
        }else{vec![]};
        let sound_bank=p.game.play.as_ref().map_or_else(||Ok(Default::default()),|v|crate::audio::EventBank::compile(&v.audio));
        let (param_specs,trigger_specs)=p.game.host().map_or_else(Default::default,|h|(h.params.clone(),h.triggers.clone()));
        Self{subjects,sound_bank,audio:crate::audio::Sources::new(p),level:None,walk:crate::navigation::walk::Mesh::from_project(p),plugins,weather:(&p.game.environment).into(),day_cycle:p.game.environment.day_cycle,atmosphere:p.game.environment.atmosphere.clone().unwrap_or_default(),plan:crate::sdk::Plan::new(p),hierarchy,npc:crate::npc::Plan::from_project(p),timelines:crate::visual::Timelines::new(p),param_specs,trigger_specs,terrain:p.game.terrain().clone(),water_y:p.game.environment.water_y,actors,world_id:p.game.id.clone(),actor_tags,budgets:p.budgets(),world_emitters,ragdoll_models:crate::physics::animated::prepare(p)}
    }
    /// Incrementally update a streamed region's stage from the prior cached stage,
    /// reusing project-invariant subsystems (sound bank, plugins, timelines, weather,
    /// budgets, ragdolls) while refreshing actor/hierarchy/SDK/emitter/terrain/walk state.
    pub(crate) fn update_stream(
        &mut self,
        source: &Project,
        entities: &[Entity],
        terrain: Terrain,
        walk: Result<Option<std::sync::Arc<crate::navigation::walk::Mesh>>>,
    ) {
        let sg = source.uses_scene_graph();
        let actor_ids = scene_graph_actor_ids_for(sg, entities);
        let mut actor_tags = BTreeMap::new();
        let mut actors = BTreeMap::new();
        for e in entities {
            if !actor_ids.contains(&e.id) {
                continue;
            }
            let driver = e.components.driver.clone().unwrap_or_default();
            actor_tags.insert(e.id.clone(), e.tags.clone());
            actors.insert(e.id.clone(), driver);
        }
        let hierarchy = SceneHierarchy::from_entities(sg, entities, &actor_ids);
        let world_emitters = WorldEmitterSpec::from_entities(&terrain, entities, &actor_ids);
        let plan = source.game.play.as_ref().and_then(|p| p.sdk.as_ref()).map(|cfg| {
            crate::sdk::Plan::from_stream_entities(
                &self.world_id,
                &source.game.rules,
                cfg.clone(),
                entities,
                &terrain,
                &hierarchy,
            )
        });
        self.actors = actors;
        self.actor_tags = actor_tags;
        self.hierarchy = hierarchy;
        self.world_emitters = world_emitters;
        self.plan = plan;
        self.terrain = terrain;
        self.walk = walk;
    }
}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct Lens{
    pub eye:[f32;3],pub target:[f32;3],pub fov:f32,
    #[serde(default)] pub roll:f32,
    #[serde(default)] pub cut:bool,
    #[serde(default)] pub focus:f32,
    #[serde(default,skip_serializing_if="Option::is_none")] pub near_meters:Option<f32>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub far_meters:Option<f32>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub viewmodel_fov:Option<f32>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub viewmodel_near_meters:Option<f32>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub viewmodel:Option<bool>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub grade:Option<crate::grading::Grade>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub optics:Option<crate::grading::Optics>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub arm:Option<Box<CameraArm>>,
}
impl Lens{
    pub fn validate(&self)->Result<()>{
        if let Some(arm)=self.arm.as_deref(){
            arm.validate()?;
            if Vec3::from_array(self.eye).distance(Vec3::from_array(self.target))>250.{
                return Err("camera.arm requires an eye within 250 m of its target".into())
            }
        }
        if let Some(g)=self.grade{g.validate()?}
        if let Some(o)=self.optics{o.compile(self.fov,1.)?;}
        crate::validate_clip_planes(self.near_meters,self.far_meters)?;
        crate::validate_viewmodel(self.viewmodel_fov,self.viewmodel_near_meters)?;
        if self.eye.iter().chain(&self.target).any(|x|!x.is_finite()||x.abs()>10000.)||(Vec3::from_array(self.eye)-Vec3::from_array(self.target)).length_squared()<0.0001
            ||!(5.0..=155.).contains(&self.fov)||self.roll.abs()>100.||!(0.0..=10000.).contains(&self.focus){
            return Err("camera requires distinct eye and target, FOV 5–155 degrees and finite roll/focus".into())
        }
        Ok(())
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
        let viewmodel_fov=match (old.viewmodel_fov,self.viewmodel_fov){
            (None,None)=>None,
            (Some(a),Some(b))=>Some(lerp(a,b)),
            (Some(a),None)=>Some(lerp(a,self.fov.clamp(10.,120.))),
            (None,Some(b))=>Some(lerp(old.fov.clamp(10.,120.),b)),
        };
        let result=Self{grade,optics,arm,eye:blend(old.eye,self.eye),target:blend(old.target,self.target),fov:lerp(old.fov,self.fov),
            roll:lerp(old.roll,self.roll),focus:lerp(old.focus,self.focus),
            near_meters:clip(old.near_meters,self.near_meters,crate::DEFAULT_NEAR_METERS),
            far_meters:clip(old.far_meters,self.far_meters,crate::DEFAULT_FAR_METERS),
            viewmodel_fov,
            viewmodel_near_meters:clip(old.viewmodel_near_meters,self.viewmodel_near_meters,crate::DEFAULT_VIEWMODEL_NEAR_METERS),
            viewmodel:self.viewmodel,cut:false};
        if result.validate().is_ok(){result}else{self.clone()}
    }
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
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub plugins:BTreeMap<String,crate::plugins::Reply>,
    #[serde(default,skip_serializing_if="crate::plugins::simulation::Storage::is_empty")]pub extensions:crate::plugins::simulation::Storage,
    #[serde(default,skip_serializing_if="Option::is_none")]pub npc:Option<crate::npc::Storage>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub locks:Option<Locks>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub weather:Option<crate::climate::Weather>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub weather_blend:Option<crate::climate::Transition>,
    pub state:Value,pub ui:Value,
    pub camera:Lens,pub previous_camera:Lens,
    #[serde(default,skip_serializing_if="Vec::is_empty")]pub views:Vec<SeatView>,
    #[serde(default,skip_serializing_if="Vec::is_empty")]pub previous_views:Vec<SeatView>,
    pub controls:BTreeMap<String,i16>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub seat_controls:BTreeMap<u8,BTreeMap<String,i16>>,
    #[serde(default,skip_serializing_if="Option::is_none")]pub xr:Option<xr::XrState>,
    pub physics:Physics,
    pub poses:BTreeMap<String,Presentation>,
    pub previous:BTreeMap<String,Presentation>,
    /// Parent-relative local transforms for Scene Graph child entities (empty in v1).
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]
    pub locals:BTreeMap<String,Transform>,
    #[serde(default,skip_serializing_if="crate::visual::joints::History::is_empty")]
    pub joint_layers:crate::visual::joints::History,
    #[serde(default,skip_serializing_if="crate::visual::ensemble::Tracks::is_empty")]
    pub ensemble:crate::visual::ensemble::Tracks,
    pub hits:Value,
    #[serde(default,skip_serializing_if="crate::params::RuntimeParams::is_empty")]pub params:crate::params::RuntimeParams,
    #[serde(default,skip_serializing_if="Option::is_none")]pub sdk:Option<crate::sdk::Storage>,
    /// Bounded world-space particle emission history (only populated for `space: "world"` emitters).
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub emitter_trails:BTreeMap<String,crate::particles::EmitterTrail>,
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
    plugins:BTreeMap<String,crate::plugins::Request>,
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
    queries:BTreeMap<String,Value>,
    finish:Option<Finish>,
    debug:Option<Value>,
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
fn deserialize_tint<'de,D:serde::Deserializer<'de>>(d:D)->std::result::Result<Option<[f32;3]>,D::Error>{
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
#[derive(Debug,Deserialize,Default)]
#[serde(default,rename_all="camelCase",deny_unknown_fields)]
struct Change{
    navigate:Option<crate::navigation::walk::Goal>,
    light:Option<illumination::LightEdit>,emitter:Option<illumination::EmitterEdit>,
    animation:Option<crate::visual::AnimationChange>,
    translation:Option<[f32;3]>,rotation:Option<[f32;4]>,scale:Option<[f32;3]>,
    visible:Option<bool>,section_mask:Option<u32>,#[serde(deserialize_with="deserialize_tint")]tint:Option<[f32;3]>,clip:Option<String>,seconds:Option<f32>,
    emission:Option<f32>,opacity:Option<f32>,enabled:Option<bool>,snap:bool,
    #[serde(default,deserialize_with="deserialize_opt_frame")]
    frame:Option<Option<String>>,
    velocity:Option<[f32;3]>,angular_velocity:Option<[f32;3]>,
    impulse:Option<[f32;3]>,force:Option<[f32;3]>,torque:Option<[f32;3]>,
    mass:Option<f32>,inertia:Option<[f32;3]>,inertia_orientation:Option<[f32;4]>,center_of_mass:Option<[f32;3]>,
    mass_properties:Option<physics::MassProperties>,
    actions:Vec<BodyAction>,
}
impl Change {
    // Rotation alone composes with a controller's translation. A competing
    // target, enabled-state edit or velocity would silently replace one owner.
    fn changes_controller(&self)->bool {
        self.translation.is_some() || self.velocity.is_some() || self.angular_velocity.is_some()
            || self.enabled.is_some() || self.actions.iter().any(|a| matches!(a,
                BodyAction::MoveAndSlide(_) | BodyAction::KinematicTarget{..}
                | BodyAction::Teleport{..} | BodyAction::Velocity(_)
                | BodyAction::AngularVelocity(_) | BodyAction::Enabled(_)))
    }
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
    fn changes_mass(&self)->bool {
        self.mass_properties.is_some()||self.mass.is_some()||self.inertia.is_some()||self.inertia_orientation.is_some()||self.center_of_mass.is_some()
            ||self.actions.iter().any(|a|matches!(a,BodyAction::MassProperties(_)))
    }
}
impl Presentation{
    pub fn sample(&self,old:&Self,t:f32)->Self{
        if t>=1.||self.visible!=old.visible{return self.clone()}
        let mix=|a,b|Vec3::from_array(a).lerp(Vec3::from_array(b),t).to_array();
        let q=Quat::from_array(old.rotation).slerp(Quat::from_array(self.rotation),t);
        let jumped=self.animation.as_ref().and_then(|a|a.locomotion.as_ref()).is_some_and(|g|g.jumped);
        let sec=if !jumped&&self.clip==old.clip&&self.seconds>=old.seconds{old.seconds+(self.seconds-old.seconds)*t}else{self.seconds};
        Self{light:self.light.as_ref().map(|v|v.interpolate(old.light.as_ref().unwrap_or(v),t)),animation:crate::visual::interpolate(self,old,t),translation:mix(old.translation,self.translation),rotation:q.to_array(),scale:mix(old.scale,self.scale),
            seconds:sec,tint:mix(old.tint,self.tint),emission:old.emission+(self.emission-old.emission)*t,
            opacity:old.opacity+(self.opacity-old.opacity)*t,..self.clone()}
    }
    fn validate(&self)->Result<()>{
        let ok=|a:&[f32],lo,hi|a.iter().all(|v| (lo..=hi).contains(v));
        if !ok(&self.translation,-10000.,10000.)||!ok(&self.scale,0.0001,1000.)||!ok(&self.tint,0.,64.)||
            !ok(&[self.emission],0.,1e4)||!ok(&[self.opacity],0.,1.)||!ok(&[self.seconds],0.,1e6)||
            !(0.999..=1.001).contains(&Quat::from_array(self.rotation).length_squared())||self.clip.as_ref().is_some_and(|s| s.len()>160){
            return Err("invalid dynamic transform, material or animation value".into())
        }
        Ok(())
    }
}
impl Arcade{
    pub fn start(p:&Project,stage:&Stage,config:&Play)->Result<Self>{
        config.validate()?;
        let extensions=stage.plugins.as_ref().map_err(Clone::clone)?.initialize(p)?;
        let navigation=stage.walk.as_ref().map_err(Clone::clone)?.as_ref().map(|_|crate::navigation::walk::Agents::default());
        let camera=p.scene.entities.iter().find_map(|e|e.components.camera.as_ref().map(|lens|{
            Lens{eye:p.position(e),target:lens.target,fov:lens.fov,near_meters:lens.near_meters,far_meters:lens.far_meters,
                viewmodel_fov:lens.viewmodel_fov,viewmodel_near_meters:lens.viewmodel_near_meters,viewmodel:lens.viewmodel,
                grade:lens.grade,optics:lens.optics,arm:None,roll:0.,focus:0.,cut:true}
        })).or_else(||p.game.passive.as_ref().map(|_|Lens{
            eye:[0.,1.,0.],target:[0.,0.,0.],fov:60.,near_meters:None,far_meters:None,
            viewmodel_fov:None,viewmodel_near_meters:None,viewmodel:None,
            grade:None,optics:None,arm:None,roll:0.,focus:0.,cut:true
        })).ok_or("a scripted world needs an opening Camera")?;
        camera.validate()?;
        let mut physics=Physics::with_body_limit(config.physics.clone(),stage.budgets.world.bodies)?;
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
            for id in &stage.hierarchy.order{
                let Some(e)=by_id.get(id.as_str())else{continue};
                let Some(actor)=stage.actors.get(&e.id)else{continue};
                let c=&e.components;
                let (t,rotation,scale)=if let Some(pid)=stage.hierarchy.parents.get(&e.id){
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
        let mut game=Self{sounds:Default::default(),sound_timeline:Default::default(),level:crate::levels::Active::start(stage),navigation,plugins:Default::default(),extensions,npc:None,sdk:None,locks:None,weather:None,weather_blend:None,physics,ensemble:Default::default(),joint_layers:Default::default(),previous:poses.clone(),poses,locals,camera:camera.clone(),previous_camera:camera,views:vec![],previous_views:vec![],state,
            ui:json!({}),controls:Default::default(),seat_controls:Default::default(),xr:None,hits:json!({}),params,emitter_trails:BTreeMap::new(),debug:Default::default(),telemetry};
        if let Some(plan)=&stage.plan{plan.start(&mut game,stage)?}
        if let Some(plan)=&stage.npc{game.npc=Some(crate::npc::Storage::start(plan,&game,&stage.terrain)?)}
        game.center_cells(stage)?;
        game.record_emitter_trails(stage,0);
        Ok(game)
    }
    pub(crate) fn record_emitter_trails(&mut self,stage:&Stage,tick:u32){
        if stage.world_emitters.is_empty(){return}
        for spec in &stage.world_emitters{
            let (pos,rot,prev_pos,prev_rot,rate,color,opacity,visible)=if let Some(actor_id)=&spec.mount_actor{
                let active_member=self.sdk.as_ref().is_none_or(|s|s.members.contains_key(actor_id));
                if active_member && let Some(pose)=self.poses.get(actor_id){
                    let visible=pose.visible&&self.physics.pose(actor_id).is_none_or(|b|b.enabled);
                    let prev=self.previous.get(actor_id).unwrap_or(pose);
                    let (pos,rot,prev_pos,prev_rot)=if spec.direct{
                        (pose.translation,pose.rotation,prev.translation,prev.rotation)
                    }else{
                        let cur_m=glam::Mat4::from_scale_rotation_translation(
                            Vec3::from_array(pose.scale),
                            Quat::from_array(pose.rotation).normalize(),
                            Vec3::from_array(pose.translation),
                        )*spec.local;
                        let prev_m=glam::Mat4::from_scale_rotation_translation(
                            Vec3::from_array(prev.scale),
                            Quat::from_array(prev.rotation).normalize(),
                            Vec3::from_array(prev.translation),
                        )*spec.local;
                        let (cp,cr)=decompose_pos_rot(cur_m);
                        let (pp,pr)=decompose_pos_rot(prev_m);
                        (cp,cr,pp,pr)
                    };
                    let (rate,base_lin)=if spec.direct && let Some(em)=&pose.emitter{
                        (em.rate,hex_to_linear(&em.color))
                    }else{
                        (spec.base_rate,spec.base_linear_color)
                    };
                    let color=[
                        base_lin[0]*pose.tint[0]*pose.emission,
                        base_lin[1]*pose.tint[1]*pose.emission,
                        base_lin[2]*pose.tint[2]*pose.emission,
                    ];
                    let opacity=(spec.config.opacity*pose.opacity).clamp(0.,1.);
                    (pos,rot,prev_pos,prev_rot,rate,color,opacity,visible)
                }else{
                    let (last_pos,last_rot)=self.emitter_trails.get(&spec.id)
                        .and_then(|t|t.samples.last())
                        .map_or((spec.static_pos,spec.static_rot),|s|(s.position,s.rotation));
                    (last_pos,last_rot,last_pos,last_rot,0.,spec.base_linear_color,spec.config.opacity,false)
                }
            }else{
                (spec.static_pos,spec.static_rot,spec.static_pos,spec.static_rot,spec.base_rate,spec.base_linear_color,spec.config.opacity,true)
            };
            self.emitter_trails.entry(spec.id.clone()).or_default().record(
                tick,pos,rot,prev_pos,prev_rot,rate,color,opacity,visible,&spec.config,
            );
        }
    }
    pub fn hud(&self)->Value{
        let mut view=self.ui.clone();
        if !self.sounds.is_empty(){view["soundCursors"]=self.sounds.snapshot()}
        else if let Some(v)=view.as_object_mut(){v.remove("soundCursors");}
        view["camera"]=json!(&self.camera);
        if let Some(level)=&self.level{view["level"]=level.summary()}
        view
    }
    pub fn actor(&self,key:&str)->Option<Value>{
        let mut actor=self.raw_actor(key)?;
        if let Some(evidence)=self.npc.as_ref().and_then(|s|s.inspect(key)){actor["npc"]=evidence}
        Some(actor)
    }
    pub(crate) fn raw_actor(&self,key:&str)->Option<Value>{
        let pose=self.poses.get(key)?;
        let mut actor=json!(pose);
        if let Some(r)=self.navigation.as_ref().and_then(|s|s.report(key)){actor["navigation"]=r;}
        if let Some(body)=self.physics.pose(key){
            actor.as_object_mut()?.extend(serde_json::to_value(body).ok()?.as_object()?.clone());
            let def=self.physics.body(key)?;
            actor["mass"]=json!(def.mass);
            actor["inertia"]=json!(self.physics.principal_inertia(key)?);
            actor["inertiaOrientation"]=json!(self.physics.principal_orientation(key)?);
            actor["centerOfMass"]=json!(def.center_of_mass);
            actor["worldCenterOfMass"]=json!(self.physics.center_of_mass(key)?);
            actor["autoInertia"]=json!(def.inertia.is_none());
        }
        Some(actor)
    }
    pub(crate) fn frame(&self,stage:&Stage,tick:u32,seed:u32,previous:&BTreeMap<String,i16>)->Result<Value>{
        self.frame_with_xr(stage,tick,seed,previous,self.xr.as_ref())
    }
    pub(crate) fn frame_with_xr(&self,stage:&Stage,tick:u32,seed:u32,previous:&BTreeMap<String,i16>,previous_xr:Option<&xr::XrState>)->Result<Value>{
        self.frame_with_xr_counted(stage,tick,seed,previous,previous_xr).map(|(frame,_)|frame)
    }
    pub(crate) fn frame_with_xr_counted(&self,stage:&Stage,tick:u32,seed:u32,previous:&BTreeMap<String,i16>,previous_xr:Option<&xr::XrState>)->Result<(Value,usize)>{
        let mut actors=serde_json::Map::new();
        let sdk_managed=stage.plan.is_some();
        let projection=stage.plan.as_ref().and_then(crate::sdk::Plan::root_only_view);
        let view=projection.filter(|v|v.pose_only());
        let mut receiving=0;
        for (key,spec) in &stage.actors{
            if !self.poses.contains_key(key){continue}
            if self.sdk.as_ref().is_some_and(|s|!s.members.contains_key(key)){continue}
            if !spec.receive.unwrap_or_else(||!self.physics.body(key).is_some_and(|b|b.kind==BodyKind::Static)){continue}
            receiving+=1;
            if sdk_managed{continue}
            if projection.is_some_and(|v|!v.includes(key)){continue}
            if let Some(view)=view{
                let pose=self.poses.get(key).ok_or("missing scripted actor")?;
                actors.insert(key.clone(),view.pose(pose,spec));
                continue
            }
            let mut actor=self.raw_actor(key).ok_or("missing scripted actor")?;
            stage.timelines.decorate(key,&mut actor,self.previous.get(key),&self.poses[key])?;
            actor["data"]=spec.data.clone();
            if let Some(handle)=self.level_handle(stage,key){actor["handle"]=json!(handle)}
            actors.insert(key.clone(),actor);
        }
        let mut held=serde_json::Map::new();let mut pressed=serde_json::Map::new();let mut released=serde_json::Map::new();
        for (key,v) in &self.controls{
            held.insert(key.clone(),json!(*v as f64/1000.));
            if *v!=0&&previous.get(key).copied().unwrap_or(0)==0{pressed.insert(key.clone(),json!(true));}
        }
        for (key,v) in previous{
            if *v!=0&&self.controls.get(key).copied().unwrap_or(0)==0{released.insert(key.clone(),json!(true));}
        }
        xr::merge_actions(self.xr.as_ref(),previous_xr,&mut held,&mut pressed,&mut released);
        let contacts=self.physics.pending_contacts();
        let recv_limit=stage.budgets.simulation.receiving_actors;
        if contacts.len()>1024{
            return Err(format!("physics.contacts budget exceeded: observed {} contacts, limit 1024 (filter layers)",contacts.len()))
        }
        if receiving>recv_limit{
            return Err(format!("simulation.receivingActors budget exceeded: observed {receiving} active actors, limit {recv_limit} (filter layers, disable Driver.receive, or raise game.budgets.simulation.receivingActors)"))
        }
        let mut frame=json!({"tick":tick,"seed":seed,"dt":1./60.,"noise":mix(seed^tick)as f64/4294967296.,
            "contacts":contacts,"hits":self.hits,"state":self.state,"input":held,"pressed":pressed,"released":released});
        if !self.seat_controls.is_empty(){frame["seatInputs"]=crate::network_view::seat_inputs_json(&self.seat_controls)}
        if let Some(xr)=&self.xr{frame["xr"]=xr.frame_json(previous_xr);}
        frame["actors"]=Value::Object(actors);
        let joints=self.physics.named_joints();
        if !joints.is_empty(){frame["joints"]=json!(joints)}
        if !self.sounds.is_empty(){frame["soundCursors"]=self.sounds.snapshot()}
        let bank=stage.sound_bank.as_ref().map_err(Clone::clone)?;
        if bank.has_parameters(){frame["soundParameters"]=self.sound_timeline.parameters(bank,tick)}
        if let Some(level)=self.level_view(stage){frame["level"]=level}
        if !stage.plugins.as_ref().map_err(Clone::clone)?.is_empty(){frame["plugins"]=json!(self.plugins)}
        if let (Some(npc),Some(plan))=(&self.npc,&stage.npc){frame["npc"]=npc.frame_with(plan,self,stage)?;}
        frame["weather"]=json!(self.weather(stage));
        Ok((frame,receiving))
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
        let result=model.bones(&self.poses,tick);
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
                        let before=model.bones(&self.previous,tick.saturating_sub(1))?;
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
                        let before=model.bones(&self.previous,tick.saturating_sub(1))?;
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
            step.events.push(Event::new(tick,"ragdoll.impact",None,None,None,&json!({
                "actor":actor_id,"other":record.other,"node":record.node,"region":record.region,
                "impulse":record.impulse,"point":record.point,"normal":record.normal
            }).to_string()));
        }
        Ok(())
    }
    fn apply_in_stage(&mut self,stage:&Stage,id:&str,mut c:Change,snapped:&mut std::collections::BTreeSet<String>)->Result<()>{
        if c.snap{snapped.insert(id.to_string());}
        if !stage.hierarchy.enabled||!stage.hierarchy.parents.contains_key(id){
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
            if !v.iter().all(|x|x.is_finite()&&x.abs()<=10000.){return Err("invalid local translation".into())}
            local.translation=v;
        }
        if let Some(v)=c.scale{
            if !v.iter().all(|x|x.is_finite()&&(0.0001..=1000.).contains(x)){return Err("invalid local scale".into())}
            local.scale=v;
        }
        let pose=self.poses.get_mut(id).ok_or_else(||format!("unknown driver {id}"))?;
        if let Some(v)=c.tint{pose.tint=v}
        if let Some(v)=c.light{pose.light.as_mut().ok_or("missing Light component")?.edit(v)?}
        if let Some(v)=c.emitter{pose.emitter.as_mut().ok_or("missing Emitter component")?.edit(v)?}
        pose.animate(c.clip,c.seconds,c.animation)?;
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
        for id in &stage.hierarchy.order{
            let Some(pid)=stage.hierarchy.parents.get(id)else{continue};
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
                            self.physics.apply(id,BodyAction::KinematicTarget{translation:wt,rotation:wq})?;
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
        for id in &stage.hierarchy.order{
            let Some(pid)=stage.hierarchy.parents.get(id)else{continue};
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
        if let Some(v)=c.light{pose.light.as_mut().ok_or("missing Light component")?.edit(v)?}
        if let Some(v)=c.emitter{pose.emitter.as_mut().ok_or("missing Emitter component")?.edit(v)?}
        pose.animate(c.clip,c.seconds,c.animation)?;
        if let Some(v)=c.visible{pose.visible=v}
        #[cfg(not(fault = "section_mask_ignore_write"))]
        if let Some(v)=c.section_mask{pose.section_mask=v}
        if let Some(v)=c.emission{pose.emission=v}
        if let Some(v)=c.opacity{pose.opacity=v}
        pose.validate()?;
        if let Some(body)=self.physics.body(id){
            let a=match(body.kind,c.translation,c.rotation){
                (BodyKind::Kinematic,Some(_),_)|(BodyKind::Kinematic,_,Some(_)) if !c.snap=>
                    Some(BodyAction::KinematicTarget{translation:pose.translation,rotation:pose.rotation}),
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
    fn record_effects(&mut self,stage:&Stage,step:&mut Step,tick:u32,seed:u32,changes:&mut Changes)->Result<()>{
        let locked=self.locks.as_ref().is_some_and(|locks|locks.has("audio"));
        for value in self.sound_timeline.tick(stage,&mut self.sounds,tick,seed,locked,std::mem::take(&mut changes.sounds))?{
            step.events.push(Event::new(tick,"audio",None,None,None,&value.to_string()));
        }
        for signal in changes.events.drain(..){
            if !valid_id(&signal.kind){return Err("invalid game event".into())}
            step.events.push(Event::new(tick,&format!("game.{}",signal.kind),None,None,None,&signal.detail.to_string()));
        }
        haptics::emit(std::mem::take(&mut changes.rumble),step,tick)?;
        Ok(())
    }
}
pub const MAX_UI_EVENTS:usize=128;
pub const MAX_UI_EVENTS_BYTES:usize=64*1024;
pub fn controls(input:&Value)->Result<BTreeMap<String,i16>>{
    crate::network_view::parse_controls(input).map(|p|p.flat)
}
impl State{
    pub(crate) fn script_tick(&mut self,commands:&[Command],nav:&Navigation,rules:&mut impl OrderPolicy,temp:&mut Scratch)->Result<Step>{
        // A private write set contains all effects, including contacts. On any
        // script or validation error the publicly observable state stays put.
        let stage=nav.stage.as_deref().ok_or("no scripted stage")?;
        let mut game=self.play.as_ref().ok_or("missing game state")?.clone();
        let tick=self.tick+1;
        let held=game.controls.clone();
        let prev_xr=game.xr;
        let mut step=Step::default();
        let mut fired_triggers=Vec::new();
        for cmd in commands{
            let accepted=cmd.seat==self.player&&cmd.action==Action::Input;
            let reason=if cmd.seat!=self.player{"foreign"}else if !accepted{"invalid_action"}else{"accept"};
            if accepted{
                let parsed=crate::network_view::parse_controls(&cmd.input)?;
                let params_only=cmd.input.as_object().is_some_and(|o|!o.is_empty()&&o.keys().all(|k|matches!(k.as_str(),"params"|"triggers")));
                if !params_only{
                    game.controls=parsed.flat;
                    if parsed.version==crate::network_view::INPUT_RECORD_V2{game.seat_controls=parsed.by_seat;}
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
                        step.events.push(Event::new(tick,&format!("trigger.{}",fired.name),None,None,None,&json!({"source":fired.source,"count":fired.count,"detail":fired.detail}).to_string()));
                        fired_triggers.push(fired);
                    }
                }
            }
            step.receipts.push(Receipt{tick,id:cmd.id.clone(),accepted,reason:reason.to_string(),per_group:vec![],groups:vec![]});
        }
        if !game.locks.as_ref().is_some_and(|v|v.has("weather")) { game.advance_weather(); }
        for event in game.sounds.advance(tick,game.locks.as_ref().is_some_and(|v|v.has("audio")))?{
            step.events.push(Event::new(tick,"audio",None,None,None,&event.to_string()));
        }
        temp.mark(crate::sdk::Cut::Inputs);
        game.sense_npc(stage,tick)?;
        temp.mark(crate::sdk::Cut::Perception);
        let (mut view,receiving)=game.frame_with_xr_counted(stage,tick,self.seed,&held,prev_xr.as_ref())?;
        game.telemetry.record_receiving(receiving);
        view["seat"]=json!(self.player);
        let messages=commands.iter().filter(|c|c.action==Action::Input&&c.seat==self.player)
          .filter_map(|c|c.input["uiEvents"].as_array()).flatten().collect::<Vec<_>>();
        if !messages.is_empty(){
            if messages.len()>MAX_UI_EVENTS{return Err("UI event budget exceeded".into())}
            view["uiEvents"]=json!(messages);
        }
        if !game.params.values.is_empty(){view["params"]=game.params.to_frame_json();}
        if !fired_triggers.is_empty(){view["triggers"]=json!(fired_triggers);}
        temp.measure(1);
        let locks=game.locks.clone().unwrap_or_default();
        let vm_scale=stage.budgets.simulation.vm_scale();
        let data=if locks.has("scripts"){json!({})}else if stage.plan.is_some(){
            crate::sdk::dispatch(&mut game,view,nav,tick,self.seed,rules,temp,&mut step,false)?
        }else{rules.frame_with_scale(&view,vm_scale)?};
        temp.measure(2);
        if locks.has("physics")&&!locks.has("scripts"){
            game.physics.consume_paused_contacts();
        }
        let mut changes:Changes=serde_json::from_value(data).map_err(|e|format!("step result: {e}"))?;
        for (k,v) in std::mem::take(&mut changes.params){
            game.params.set(&stage.param_specs,&k,&v,crate::params::ParamSource::Script,tick)?;
        }
        if fired_triggers.len()+changes.triggers.len()>crate::params::MAX_TRIGGERS_PER_TICK{
            return Err("trigger budget exceeded".into());
        }
        for item in std::mem::take(&mut changes.triggers){
            let (name,detail)=crate::params::parse_trigger_item(&item)?;
            let fired=game.params.fire(&stage.trigger_specs,name,detail,crate::params::ParamSource::Script,tick)?;
            step.events.push(Event::new(tick,&format!("trigger.{}",fired.name),None,None,None,&json!({"source":fired.source,"count":fired.count,"detail":fired.detail}).to_string()));
        }
        if let Some(state)=changes.state.take(){
            if !state.is_object()||state.to_string().len()>65536{return Err("state must be an object up to 64 KiB".into())}
            game.state=state;
        }
        if let Some(ui)=changes.ui.take(){
            if !ui.is_object()||ui.to_string().len()>32768{return Err("ui must be an object up to 32 KiB".into())}
            game.ui=ui;
        }
        // Immediate mode: each step replaces the set. Stored as returned and never read here.
        game.debug.set(changes.debug.take());
        game.previous_camera.clone_from(&game.camera);
        game.camera.cut=false;
        if let Some(cam)=changes.camera.take(){cam.validate()?;if !locks.has("camera"){game.camera=cam;}}
        game.commit_views(changes.views.take(),locks.has("camera"))?;
        // A weather lock holds both the current value and any active blend.
        // Explicit run.intervene patches still use the checked setter directly.
        if let Some(w)=changes.weather.take() && !locks.has("weather"){game.set_weather(stage,w)?;}
        if locks.has("audio"){changes.sounds.clear()}
        game.commit_npc(stage,changes.npc.take())?;
        game.call_plugins(stage,tick,self.seed,std::mem::take(&mut changes.plugins))?;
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
        let change_limit=stage.budgets.simulation.actor_changes;
        if changes.queries.len()>64{
            return Err(format!("simulation.queries budget exceeded: observed {}, limit 64",changes.queries.len()))
        }
        if changes.actors.len()>change_limit{
            return Err(format!("simulation.actorChanges budget exceeded: observed {} distinct actors, limit {change_limit} (raise game.budgets.simulation.actorChanges)",changes.actors.len()))
        }
        game.telemetry.record_changes(changes.actors.len());
        if changes.joints.len()>256{return Err("tick budget is 256 joint changes".into())}
        let mut hits=serde_json::Map::new();
        let mut results=0;
        let mut water=crate::water::Queries::default();
        let providers=crate::plugins::simulation::providers::Budget::default();
        let cache=crate::physics::FrameQueries::default();
        cache.expect(changes.queries.len());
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
                let sample=water.sample(stage,&game.physics,tick,&query,game.water_provider(stage,tick-1,self.seed,&providers))?;
                results+=usize::from(!sample.is_null());
                sample
            }else{
                let query:PhysicsQuery=serde_json::from_value(query).map_err(|e|format!("queries.{key}: {e}"))?;
                let list=cache.cast(&game.physics,&stage.terrain,&query)?;
                results+=list.len();json!(list)
            };
            if results>512{return Err("more than 512 hits in a single tick".into())}
            hits.insert(key,value);
        }
        game.hits=Value::Object(hits);
        temp.mark(crate::sdk::Cut::Queries);
        game.previous.clone_from(&game.poses);
        game.joint_layers.advance(&locks);
        if game.locks.is_none(){
            for pose in game.poses.values_mut(){pose.advance_animation();}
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
        let mut changed_mass=std::collections::BTreeSet::new();
        let mut changed_motion=std::collections::BTreeSet::new();
        let mut snapped=std::collections::BTreeSet::new();
        for(id,mut change)in changes.actors{
            if locks.actors.contains(&id)||locks.has("physics")&&game.physics.body(&id).is_some(){continue}
            if locks.has("animation"){change.animation=None;change.clip=None;change.seconds=None;}
            if change.animation.as_ref().and_then(|a|a.locomotion.as_ref()).is_some_and(|q|q.enabled){
                stage.timelines.require_locomotion(&id)?;
            }
            if !game.extensions.is_empty() && change.changes_mass(){changed_mass.insert(id.clone());}
            if !game.extensions.is_empty() && change.changes_controller(){changed_motion.insert(id.clone());}
            game.apply_in_stage(stage,&id,change,&mut snapped).map_err(|e|format!("actors.{id}: {e}"))?;
        }
        game.propagate_transforms(stage,&snapped)?;
        if !locks.has("physics"){
            for(id,edit)in std::mem::take(&mut changes.joints){game.physics.tune(&id,&edit).map_err(|e|format!("joints.{id}: {e}"))?;}
            if !game.physics.config().ragdolls.is_empty(){game.switch_ragdolls(stage,tick,&locks)?;}
        }
        temp.measure(3);
        if !game.extensions.is_empty()&&!locks.has("physics"){
            game.systems_owned(stage,tick,self.seed,crate::plugins::simulation::Phase::PrePhysics,changed_mass,changed_motion)?;
        }
        if !game.physics.is_empty()&&!locks.has("physics"){
            game.step_bodies(stage,tick,self.seed,&locks,&providers)?;
            for(id,body)in game.physics.poses(){
                let Some(target)=game.poses.get_mut(id)else{
                    if game.physics.cell_owner(id).is_some(){continue}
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
                step.events.push(Event::new(tick,kind,None,None,None,&json!([&c.a,&c.b]).to_string()))
            }
        }
        // A post hook that consumes final joint attachments needs the same
        // foot planting/IK controls the renderer receives at alpha = 1.
        let post = !game.extensions.is_empty()&&!locks.has("physics");
        let posed = post && stage.plugins.as_ref().is_ok_and(|p|p.final_pose_hooks());
        if post&&!posed{
            game.systems(stage,tick,self.seed,crate::plugins::simulation::Phase::PostPhysics)?;
        }
        temp.mark(crate::sdk::Cut::Physics);
        if !locks.has("animation"){
            stage.timelines.locomote(&mut game,&stage.terrain,tick,&locks)?;
            if !game.extensions.is_empty() && stage.plugins.as_ref().is_ok_and(|p|p.animation_hooks()) {
                game.systems(stage,tick,self.seed,crate::plugins::simulation::Phase::Animation)?;
            }
        }
        if posed{
            game.systems(stage,tick,self.seed,crate::plugins::simulation::Phase::PostPhysics)?;
        }
        game.record_emitter_trails(stage,tick);
        let (total,active,sleeping,static_b)=game.physics.body_counts();
        game.telemetry.record_physics(total,active,sleeping,static_b);
        temp.measure(4);
        if let Some(directive)=changes.level{
            if changes.finish.is_some(){return Err("a tick cannot finish and request a level".into())}
            game.request_level(stage,&mut step,tick,self.limit,directive)?;
        }
        game.advance_cells(stage,tick,&changes.distant,&mut step)?;
        if game.level.as_ref().is_some_and(|v|v.entered==tick&&!v.cells.as_ref().is_some_and(|s|s.continuous_camera)){game.camera.cut=true;}
        let end=changes.finish.or_else(||(tick==self.limit).then_some(Finish{win:false,reason:"time_limit".into()}));
        if let Some(end)=end{
            if end.reason.trim().is_empty()||end.reason.len()>256{return Err("finish needs a reason of 1–256 bytes".into())}
            step.events.push(Event::new(tick,"match.ended",None,None,None,&end.reason));
            self.result=Some(MatchEnd{tick,winner:end.win.then_some(0),reason:end.reason,active:vec![1]});
        }
        self.tick=tick;self.orders+=step.receipts.iter().filter(|r|r.accepted).count()as u32;
        self.play=Some(game);
        temp.measure(5);
        Ok(step)
    }
}
#[cfg(test)]
mod freeze_tests;
#[cfg(test)]
mod tests{
 use super::*;
 fn start(src:&str)->Run{
    let mut p=fixtures::example();
    p.game.armies.clear();p.game.play=Some(Play::default());p.game.terrain=Some(Terrain::default());
    p.kits.clear();p.game.requirements.clear();
    p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,
     "entities":[{"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
        {"id":"mover","name":"Actor","components":{"Driver":{"data":{"rate":2}}}}]})).unwrap();
    p.scripts.insert(p.game.rules.clone(),src.into());
    Run::new(&p,&cook_rules(src).unwrap(),119,0).unwrap()
 }
 fn input(tick:u32,id:&str,x:f32)->Command{Command{id:id.into(),tick,action:Action::Input,input:json!({"right":x}),..Default::default()}}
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
    p.game.armies.clear();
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
    let mut fork=r.branch(2).unwrap();
    fork.set_param("fuse.progress",json!(0.9)).unwrap();
    fork.advance(3).unwrap();
    assert_ne!(fork.state.digest(),d5);
    assert!((fork.gpu_params(None)[0][0]-0.9).abs()<1e-6);
    // GPU extension shader binding `@params` validates and compiles via Naga
    let graph:crate::extension_gpu::Graph=serde_json::from_value(json!({
        "abi":1,
        "budget":{"bytes":4096,"invocations":64,"vertices":0},
        "resources":{"out":{"kind":"buffer","format":"f32","bytes":16}},
        "passes":[{
            "id":"read_params","stage":"compute","groups":[1,1,1],"workgroup":[1,1,1],
            "bindings":[
                {"resource":"@params","name":"params"},
                {"resource":"out","name":"dst","access":"readWrite"}
            ],
            "source":"@compute @workgroup_size(1) fn cs_main(){dst[0]=params[0].x+params[64].x;}"
        }]
    })).unwrap();
    let grants=["gpu.frame","gpu.storage","gpu.compute"].into_iter().map(String::from).collect();
    crate::extension_gpu::validate(&graph,&grants,&grants,&Default::default()).unwrap();
 }
 fn door(src:&str)->Run{
    let mut p=fixtures::example();
    p.game.armies.clear();p.game.terrain=Some(Terrain::default());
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
}
