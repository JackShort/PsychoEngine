use serde::{Serialize, Deserialize};
use std::collections::{BTreeSet,BTreeMap};
use crate::{ENGINE_API,MAX_SOLDIERS,MAX_GROUPS,MAX_TICKS,Result,fingerprint};

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct Project {
    pub game: Game,
    pub scene: Scene,
    #[serde(default,skip_serializing_if="serde_json::Value::is_null")] pub ui:serde_json::Value,
    #[serde(default)] pub routes:BTreeMap<String,serde_json::Value>,
    #[serde(default)] pub kits:BTreeMap<String,serde_json::Value>,
    #[serde(default)] pub scripts:BTreeMap<String,String>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")] pub documents:BTreeMap<String,serde_json::Value>,
    #[serde(default)] pub assets:BTreeMap<String,Asset>,
}

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct Asset {
    pub digest:String,
    pub format:String,
    pub source:String,
    pub license:String,
    #[serde(default)] pub author:String,
    #[serde(default)] pub distribute:bool,
    #[serde(default)] pub bytes:usize,
    #[serde(default)] pub settings:serde_json::Value,
}

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct Game {
    pub schema:u32,pub id:String,pub name:String,pub scene:String,pub seed:u32,
    pub tick_limit:u32,pub armies:Vec<Army>,pub rules:String,
    pub environment:Environment,
    #[serde(default,skip_serializing_if="Option::is_none")]pub gpu:Option<crate::graphics::Graph>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub play:Option<crate::Play>,
    /// Extension host for a world with a separate controller.
    #[serde(default,skip_serializing_if="Option::is_none")] pub passive:Option<crate::Play>,
    /// Exact project-owned pins. Local paths, account names and credentials are never game data.
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub package_lock:BTreeMap<String,PackagePin>,
    /// Authoring pins and typed delivery proofs. Stripped after checking the web target.
    #[cfg(feature="compiler")]
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub native_extensions:BTreeMap<String,serde_json::Value>,
    #[serde(default,skip_serializing_if="Option::is_none")]pub terrain:Option<crate::Terrain>,
    #[serde(default)] pub requirements:Vec<String>,
    #[serde(default)] pub description:String,
}

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct PackagePin {
    pub version:String,
    pub registry:String,
    /// Optional only for earlier checkouts produced before source-qualified locks.
    #[serde(default,skip_serializing_if="Option::is_none")]pub source:Option<PackageSource>,
    /// SHA-256 of the individual, immutable release archive.
    pub sha256:String,
    /// Fingerprint of the expanded manifest, grants and compiled guest.
    pub runtime:String,
    pub permissions:BTreeSet<String>,
    pub dependencies:BTreeMap<String,String>,
    #[serde(default,skip_serializing_if="Option::is_none")]pub request:Option<String>,
}
/// Portable provenance, excluding paths and account names. The engine checks
/// the SemVer range when importing a project and before it builds a player.
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct PackageSource {
    pub kind:String,
    pub identity:String,
    #[serde(default,skip_serializing_if="Option::is_none")]pub index:Option<String>,
    #[serde(default,skip_serializing_if="Option::is_none")]pub commit:Option<String>,
    pub engine:String,
    pub abi:u32,
    pub targets:BTreeSet<String>,
}
impl PackageSource {
    pub fn valid(&self, archive:&str)->bool{
        let hex=|s:&str,n:usize|s.len()==n&&s.bytes().all(|b|b.is_ascii_hexdigit()&&!b.is_ascii_uppercase());
        if !hex(&self.identity,64)||self.engine.is_empty()||self.engine.len()>96||
            self.index.as_ref().is_some_and(|d|!hex(d,64)){return false}
        match self.kind.as_str(){
            "github"|"githubMirror"=>self.index.is_some()&&self.commit.as_ref().is_some_and(|c|hex(c,40)),
            "snapshot"=>self.index.as_ref()==Some(&self.identity)&&self.commit.is_none(),
            "archive"=>self.identity==archive&&self.index.is_none()&&self.commit.is_none(),
            _=>false,
        }
    }
}
impl Game {
    pub fn host(&self)->Option<&crate::Play>{self.play.as_ref().or(self.passive.as_ref())}
    /// Installation opts controller-driven worlds into fixed-step hooks.
    pub fn host_or_insert(&mut self)->&mut crate::Play{
        if let Some(play)=&mut self.play{return play}
        self.passive.get_or_insert_with(crate::Play::default)
    }
    pub fn prune_host(&mut self){
        if let Some(host)=&mut self.passive{
            host.bindings.retain(|_,components|{
                components.retain(|key,_|host.plugins.contains_key(key));
                !components.is_empty()
            });
            if host.plugins.is_empty()&&host.extension_requirements.is_empty(){self.passive=None}
        }
    }
    fn packages_match(&self)->bool{
        let lock=&self.package_lock;
        if lock.is_empty(){return true}
        let Some(play)=self.host() else{return false};
        if lock.len()>crate::plugins::MAX_PLUGINS{return false}
        let mut used=BTreeSet::new();
        let mut ready=BTreeSet::new();
        for (id,pin) in lock{
            let Some(plugin)=play.plugins.get(id) else{return false};
            if let Some(source)=&pin.source{
                if !source.valid(&pin.sha256)||source.abi!=plugin.manifest.abi||
                    source.targets!=plugin.manifest.targets{return false}
            }
            if !valid_id(&pin.registry)||pin.sha256.len()!=64||!pin.sha256.bytes().all(|b|b.is_ascii_hexdigit())||
                pin.version!=plugin.manifest.version||pin.permissions!=plugin.grants||
                pin.runtime!=fingerprint(plugin)||pin.request.as_ref().is_some_and(|v|v.is_empty()||v.len()>96)||
                pin.dependencies.len()>lock.len()||pin.dependencies.values().any(|v|v.is_empty()||v.len()>96){return false}
            if pin.request.is_some(){used.insert(id);}
            used.extend(pin.dependencies.keys());
        }
        // Every pin is either requested directly or reachable from a direct root.
        // Repeatedly eliminating leaves also rejects cycles and missing dependencies.
        for _ in 0..lock.len(){
            for (id,pin) in lock{
                if used.contains(id)&&pin.dependencies.keys().all(|k|ready.contains(k)){
                    ready.insert(id);
                }
            }
            if ready.len()==lock.len(){return true}
        }
        false
    }
}

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Army {
   pub id:String,pub name:String,pub color:String,pub emblem:String,
}

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase",default,deny_unknown_fields)]
pub struct Environment {
    pub sun:[f32;3],pub sun_strength:f32,pub fog:f32,pub exposure:f32,
    pub wind:f32,pub clouds:f32,pub rain:f32,pub water_y:f32,
    pub vegetation:f32,pub day_cycle:f32,pub terrain_seed:u32,
    #[serde(skip_serializing_if="Option::is_none")] pub sky:Option<Sky>,
    #[serde(skip_serializing_if="Option::is_none")] pub grade:Option<crate::grading::Grade>,
    #[serde(skip_serializing_if="Vec::is_empty")] pub reflection_probes:Vec<crate::reflections::ReflectionProbe>,
    #[serde(skip_serializing_if="Option::is_none")] pub atmosphere:Option<crate::climate::Atmosphere>,
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(default,rename_all="camelCase",deny_unknown_fields)]
pub struct Sky{
    pub asset:Option<String>,pub tint:String,pub brightness:f32,pub yaw:f32,pub ambient:f32,
    #[serde(skip_serializing_if="Option::is_none")] pub filter:Option<SkyFilter>,
}
#[derive(Clone,Copy,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="camelCase")]
pub enum SkyFilter{ Ggx, Box }
impl Default for Sky{
    fn default()->Self{Self{asset:None,filter:None,tint:"#FFFFFF".into(),brightness:1.,yaw:0.,ambient:1.}}
}
impl Default for Environment {
    fn default()->Self { Self{sun:[-0.64,0.59,-0.49],sun_strength:3.6,fog:0.7,exposure:1.05,wind:1.,clouds:0.45,rain:0.,water_y:-0.6,vegetation:1.,day_cycle:0.,terrain_seed:83,sky:None,grade:None,reflection_probes:vec![],atmosphere:None}}
}

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    pub schema:u32,pub scene:String, pub entities:Vec<Entity>,
    #[serde(default)] pub prefabs:BTreeMap<String,Components>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")] pub recipes:BTreeMap<String,serde_json::Value>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")] pub instances:BTreeMap<String,Instance>,
}

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Instance{
    pub prefab:String,
    pub original:Components,
}

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Entity {
    pub id:String,pub name:String,
    #[serde(default,skip_serializing_if="Option::is_none")] pub parent:Option<String>,
    #[serde(default)] pub tags:Vec<String>,
    pub components:Components
}

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Default)]
#[serde(default,deny_unknown_fields,rename_all="PascalCase")]
pub struct Components {
    pub transform:Transform,
    #[serde(skip_serializing_if="BTreeMap::is_empty")]
    pub extensions:crate::plugins::simulation::Attachments,
    #[serde(skip_serializing_if="Option::is_none")] pub visual:Option<crate::Visual>,
    #[serde(skip_serializing_if="Option::is_none")] pub body:Option<crate::Body>,
    #[serde(skip_serializing_if="Option::is_none")] pub driver:Option<crate::Driver>,
    #[serde(skip_serializing_if="Option::is_none", rename="battle.Formation")]
    pub formation:Option<Formation>,
    #[serde(skip_serializing_if="Option::is_none")]pub player:Option<crate::Player>,
    #[serde(skip_serializing_if="Option::is_none")]pub walkable:Option<crate::Walkable>,
    #[serde(skip_serializing_if="Option::is_none")]pub goal:Option<crate::Objective>,
    #[serde(skip_serializing_if="Option::is_none")]pub interaction:Option<crate::Interaction>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub prop:Option<Prop>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub collider:Option<Collider>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub light:Option<Light>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub camera:Option<Camera>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub emitter:Option<Emitter>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub decal:Option<Decal>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub policy:Option<crate::npc::PolicyBinding>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub spot:Option<crate::npc::Spot>,
    #[serde(skip_serializing_if="BTreeMap::is_empty")]
    pub custom:BTreeMap<String,serde_json::Value>
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(default,deny_unknown_fields)]
pub struct Transform {pub translation:[f32;3],pub rotation:[f32;4],pub scale:[f32;3]}
impl Default for Transform {fn default()->Self{ Self{translation:[0.;3],rotation:[0.,0.,0.,1.],scale:[1.;3]} }}
impl Transform {
    pub fn at(x:f32,y:f32,z:f32)->Self { Self{translation:[x,y,z],..Self::default()} }
    pub fn yaw(&self)->f32 {2.*self.rotation[1].atan2(self.rotation[3])}
    pub fn with_yaw(mut self,t:f32)->Self {
      self.rotation=[0.,(t*0.5).sin(),0.,(t*0.5).cos()];self
    }
}
#[derive(Clone,Copy,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="lowercase")]
pub enum Role {Foot,Cavalry,Siege}
impl Role {
    pub fn name(&self)->&'static str{match self{Self::Foot=>"foot",Self::Cavalry=>"cavalry",Self::Siege=>"siege"}}
    pub fn radius(self)->i32{match self{Self::Foot=>42,Self::Cavalry=>72,Self::Siege=>102}}
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct Formation {
 pub owner:String,pub kind:Role,pub count:u16,pub columns:u16,
 pub spacing_m:f32,pub facing:[i32;2],
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(default,deny_unknown_fields,rename_all="camelCase")]
pub struct Prop {pub kind:String,pub tint:String,pub roughness:f32,pub metallic:f32,pub casts_shadow:bool,pub asset:Option<String>,pub size:[f32;3],pub variant:u32}
impl Default for Prop {fn default()->Self{Self{kind:"box".into(),tint:"#ffffff".into(),roughness:0.72,metallic:0.,casts_shadow:true,asset:None,size:[1.;3],variant:0}}}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Collider {pub radius:f32,#[serde(default)] pub sensor:bool}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Light {
    pub color:String,pub lumens:f32,pub radius:f32,
    #[serde(default,skip_serializing_if="Option::is_none")] pub spot:Option<crate::illumination::Spot>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub shadow:Option<crate::illumination::Shadow>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub scattering:Option<f32>,
    /// Size and shape of the emitter. A point light without one.
    #[serde(default,skip_serializing_if="Option::is_none")] pub source:Option<crate::illumination::Source>,
    /// A spot's photometric or projected distribution, from a profile asset.
    #[serde(default,skip_serializing_if="Option::is_none")] pub profile:Option<crate::illumination::Profile>,
    /// Optional source of the switch and the lamp mesh to drive with it.
    #[serde(default,rename="whenComplete",skip_serializing_if="Option::is_none")] pub when_complete:Option<String>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub emissive:Option<String>,
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Camera {pub target:[f32;3],pub fov:f32,
    #[serde(default,skip_serializing_if="Option::is_none")] pub grade:Option<crate::grading::Grade>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub optics:Option<crate::grading::Optics>,
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Emitter {pub kind:String,pub rate:f32,pub color:String,
    #[serde(default,skip_serializing_if="Option::is_none")]pub simulation:Option<crate::particles::Config>}
/// A box that projects a colour onto the surfaces inside it, along the
/// entity's local -Y axis. `size` is its width, depth along the projection
/// and length in metres, before the transform's scale.
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Decal {pub size:[f32;3],pub color:String,
    #[serde(default="decal_opacity")]pub opacity:f32,
    /// `box` fills the footprint. `disc` fills the ellipse inside it.
    #[serde(default="decal_shape")]pub shape:String,
    /// Fraction of the footprint, from the rim inward, over which it fades.
    #[serde(default="decal_edge")]pub edge:f32,
    /// Replaces the roughness of the surface under the decal.
    #[serde(default,skip_serializing_if="Option::is_none")]pub roughness:Option<f32>,
    /// A named surface painted through the box: its colour times `color`,
    /// its opacity, normal, roughness and metalness.
    #[serde(default,skip_serializing_if="Option::is_none")]pub texture:Option<String>,
    /// Replaces the metalness of the surface under the decal.
    #[serde(default,skip_serializing_if="Option::is_none")]pub metallic:Option<f32>,
    /// Strength of the texture's normal map, 0 to 2.
    #[serde(default="decal_normal",skip_serializing_if="is_one")]pub normal:f32,
    /// Light the decal gives off, as a multiple of its colour, or of the
    /// colour of `emissive` when that names a surface.
    #[serde(default,skip_serializing_if="is_zero")]pub emission:f32,
    #[serde(default,skip_serializing_if="Option::is_none")]pub emissive:Option<String>}
fn decal_opacity()->f32{1.}
fn decal_normal()->f32{1.}
fn is_one(v:&f32)->bool{*v==1.}
fn is_zero(v:&f32)->bool{*v==0.}
fn decal_shape()->String{"box".into()}
fn decal_edge()->f32{0.1}
impl Decal {
    pub const LIMIT:usize=256;
    pub fn valid(&self)->bool{
        valid_color(&self.color)&&self.size.iter().all(|v|(0.01..=64.).contains(v))&&(0.0..=1.).contains(&self.opacity)
            &&matches!(self.shape.as_str(),"box"|"disc")&&(0.0..=1.).contains(&self.edge)&&self.roughness.is_none_or(|v|(0.0..=1.).contains(&v))
            &&self.metallic.is_none_or(|v|(0.0..=1.).contains(&v))&&(0.0..=2.).contains(&self.normal)&&(0.0..=128.).contains(&self.emission)
    }
    /// Surfaces the decal reads, in the order texture, emissive.
    pub fn surfaces(&self)->impl Iterator<Item=&String>{self.texture.iter().chain(&self.emissive)}
}

pub fn valid_id(s:&str)->bool{
    !s.is_empty()&&s.len()<=96&&s.as_bytes()[0].is_ascii_alphanumeric()&&s.chars().all(|c|c.is_ascii_alphanumeric()||"_-.".contains(c))
}
pub fn valid_color(s:&str)->bool{s.len()==7&&s.starts_with('#')&&s[1..].chars().all(|v| v.is_ascii_hexdigit())}
#[derive(Debug,Serialize,Deserialize,Clone,PartialEq)]
pub struct Issue{pub rule:String,pub path:String,pub message:String}
#[derive(Default,Debug,Serialize,Deserialize,Clone,PartialEq)]
pub struct Counts {#[serde(default,skip_serializing_if="zero")]pub players:usize,pub soldiers:usize,pub horses:usize,pub siege:usize,pub groups:usize,pub sides:Vec<usize>}

fn zero(v:&usize)->bool{*v==0}
impl Project {
    pub fn by_id(&self,id:&str)->Option<&Entity> {self.scene.entities.iter().find(|e|e.id==id)}
    pub fn side(&self,id:&str)->Option<usize> {self.game.armies.iter().position(|a|a.id==id)}
    pub fn counts(&self)->Counts{
        let mut c=Counts{sides:vec![0;self.game.armies.len()],..Default::default()};
        c.players=self.scene.entities.iter().filter(|e|e.components.player.is_some()).count();
        for f in self.scene.entities.iter().filter_map(|e|e.components.formation.as_ref()){
            c.groups+=1;c.soldiers+=f.count as usize;
            if let Some(t)=self.side(&f.owner){c.sides[t]+=f.count as usize;}
            if f.kind==Role::Cavalry{c.horses+=f.count as usize;}
            if f.kind==Role::Siege{c.siege+=1;}
        } c
    }
    pub fn validate(&self)->Result<()>{
        let v=self.issues();
        if v.is_empty(){Ok(())}else{Err(serde_json::to_string(&v).unwrap())}
    }
    pub fn issues(&self)->Vec<Issue>{
        let mut issues=Vec::new();
        let mut check=|ok:bool,rule:&str,path:&str,message:&str|if !ok{issues.push(Issue{rule:rule.into(),path:path.into(),message:message.into()})};
        check(self.game.packages_match(),"package.lock","game.packageLock","Package graph, runtime or permissions disagree with the project lock");
        if let Some(passive)=&self.game.passive{
            check(self.game.play.is_none(),"plugin.conflict","game.passive","Choose exactly one extension host");
            check(!passive.plugins.is_empty(),"plugin.missing","game.passive","Install a plugin or omit the passive host");
            check(passive.levels.is_none()&&passive.sdk.is_none()&&passive.npc.is_none()
                && passive.state.is_null()&&passive.controls.is_null()&&passive.ui.is_null()&&passive.audio.is_null(),
                "plugin.controller","game.passive","A passive host may configure plugins, bindings, navigation and physics");
            if let Err(e)=passive.validate(){check(false,"plugin.invalid","game.passive",&e)}
            if let Err(e)=crate::plugins::Plan::from_project(self){check(false,"plugin.invalid","game.passive.plugins",&e)}
        }
        if let Some(play)=&self.game.play{
            check(play.bindings.is_empty(),"plugin.controller","game.play.bindings","Use Extensions on authored scene entities");
            if let Some(levels)=&play.levels && let Err(e)=levels.validate_project(self){
                check(false,"level.invalid","game.play.levels",&e)
            }
            if let Err(e)=crate::plugins::Plan::from_project(self){check(false,"plugin.invalid","game.play.plugins",&e)}
            if let Some(plan)=&play.sdk{
                if let Err(e)=plan.validate_project(self){check(false,"sdk.invalid","game.play.sdk",&e)}
            }
            if let Err(e)=play.validate(){check(false,"play.invalid","game.play",&e)}
            if let Err(e)=crate::npc::validate_project_entities(self){check(false,"npc.invalid","scene",&e)}
            check(self.game.armies.is_empty()&&!self.scene.entities.iter().any(|e|e.components.player.is_some()),"play.conflict","game.play","Script control owns its own player");
        }
        if let Err(message)=self.level(){check(false,"journey.level","scene",&message);}
        if let Err(message)=self.battle_settings(){check(false,"kit.parameters","kits/battle.companies",&message);}
        check(self.scene.schema==ENGINE_API&&self.game.schema==ENGINE_API,"schema.version","schema","Expected schema 1");
        check(self.game.scene==self.scene.scene&&valid_id(&self.scene.scene),"scene.reference","game.scene","Missing startup scene");
        check(valid_id(&self.game.id)&&!self.game.name.is_empty()&&self.game.name.len()<=100,"game.identity","game","Invalid game ID or name");
        check(self.game.tick_limit>0&&self.game.tick_limit<=MAX_TICKS,"time.range","game.tickLimit","Must be within 1..36000");
        check(self.game.armies.is_empty()||(2..=4).contains(&self.game.armies.len()),"armies.size","game.armies","Expected two to four seats");
        check(self.scripts.contains_key(&self.game.rules),"script.missing","game.rules","Gameplay script is missing");
        let mut ids=BTreeSet::new();
        for f in &self.game.armies {
            check(valid_id(&f.id)&&ids.insert(&f.id),"army.id",&f.id,"Invalid or repeated army ID");
            check(valid_color(&f.color)&&!f.name.is_empty()&&f.name.len()<64,"army.color",&f.id,"Expected name and #RRGGBB color");
            check(["oak","sun","river","thorn"].contains(&f.emblem.as_str()),"army.emblem",&f.id,"Expected oak, sun, river or thorn");
        }
        if let Err(message)=self.game.terrain().validate(){check(false,"terrain.invalid","game.terrain",&message)}
        if let Some(s)=&self.game.terrain().surfaces && let Err(e)=s.check_assets(self){
            check(false,"terrain.surface","game.terrain.surfaces",&e)
        }
        if let Some(water)=&self.game.terrain().hydrology && let Err(e)=water.validate_owners(self){
            check(false,"water.owner","game.terrain.hydrology",&e);
        }
        self.game.environment.check(self,&mut check);
        if let Some(graph)=&self.game.gpu{
            if let Err(message)=graph.check_project(self){check(false,"gpu.program","game.gpu",&message)}
        }
        check(self.scene.entities.len()<=16384,"scene.limit","scene","Too many entities");
        ids.clear();
        let mut lights=0;
        let (mut emitters,mut slots)=(0usize,0u32);
        let mut decals=0usize;
        let mut driven=BTreeSet::new();
        for e in &self.scene.entities {
            let id=&e.id;
            check(valid_id(id)&&ids.insert(id),"entity.id",id,"Invalid or repeated ID");
            let mut parent=e.parent.as_ref(); let mut seen=BTreeSet::new();
            while let Some(p)=parent {
                if !seen.insert(p)||seen.len()>32{check(false,"transform.cycle",id,"Parent cycle or hierarchy depth above 32");break;}
                let Some(pe)=self.by_id(p) else {check(false,"parent.missing",id,"Parent does not exist");break};
                check(pe.components.transform.scale==[1.;3],"transform.parent_scale",id,"Parent must have unit scale");
                parent=pe.parent.as_ref();
            }
            let c=&e.components;
            let tr=&c.transform;
            check(tr.translation.iter().all(|t| t.abs()<=2000.)&&tr.scale.iter().all(|v| *v>0.&&*v<=200.)&&(tr.rotation.iter().map(|v|v*v).sum::<f32>()-1.).abs()<0.001,"transform.bounds",id,"Invalid position, scale or rotation quaternion");
            if let Some(f)=&c.formation{
                check(self.side(&f.owner).is_some(),"formation.owner",id,"Unknown owner");
                check(e.parent.is_none()&&tr.translation[0].abs()<=50.&&tr.translation[2].abs()<=50.,"formation.spawn",id,"Formation spawn must be a map root inside 50m");
                check(f.count>0&&f.count<=64&&f.columns>0&&f.columns<=f.count&&f.spacing_m>=f.kind.radius()as f32/50.&&f.spacing_m<=5.&&f.facing!=[0,0]&&f.facing.iter().all(|v|(-1000..=1000).contains(v)),"formation.slots",id,"Invalid rank width, facing or spacing");
                check(f.kind!=Role::Siege||f.count==2,"formation.crew",id,"Each siege group must have exactly two crew");
            }
            if let Some(p)=&c.prop{
                check(valid_color(&p.tint)&&(0.0..=1.).contains(&p.roughness)&&(0.0..=1.).contains(&p.metallic)&&p.size.iter().all(|s|*s>0.&&*s<=100.),"material.range",id,"Invalid material or dimensions");
                check(["box","tree","pine","rock","ruin","arch","cart","tower","wall","shrub","tent","banner","bridge","house","mesh","torch","water","windmill","fence"].contains(&p.kind.as_str()),"prop.kind",id,"Unknown prop type");
                if let Some(a)=&p.asset{check(self.assets.contains_key(a),"asset.missing",id,"Unknown source asset")}
                check(p.kind!="mesh"||p.asset.is_some(),"asset.reference",id,"A mesh requires an asset");
            }
            if let Some(l)=&c.light{
                lights+=1;
                if let Some(link)=&l.when_complete{
                    check(self.by_id(link).is_some_and(|e|e.components.interaction.is_some()),"light.trigger",id,"whenComplete needs an existing interaction");
                }
                if let Some(link)=&l.emissive{
                    check(driven.insert(link)&&self.by_id(link).is_some_and(|e|e.components.prop.as_ref().is_some_and(|p|p.kind=="torch")),"light.emissive",id,"emissive needs a torch driven by a single light");
                }
                check(l.scattering.is_none_or(|g|(0.0..=4.).contains(&g)),"light.scattering",id,"Use an in-scattering gain in 0–4");
                check(l.spot.as_ref().is_none_or(|s|s.valid()),"light.spot",id,"Use a nonzero local direction and 0 ≤ inner < outer ≤ 89 degrees");
                if let Some(Err(message))=l.source.as_ref().map(|s|s.check(l.radius,l.spot.is_some())){check(false,"light.source",id,message)}
                check(l.profile.as_ref().is_none_or(|q|l.spot.is_some()&&q.roll.is_finite()&&q.roll.abs()<=360.&&self.assets.get(&q.asset).is_some_and(|a|a.format=="profile")),"light.profile",id,"A profile needs a spot light, a roll within ±360° and an imported profile asset");
                check(valid_color(&l.color)&&(0.1..=100.).contains(&l.radius)&&(0.0..=200000.).contains(&l.lumens),"light.range",id,"Invalid light units");
            }
            if let Some(d)=&c.collider{check(d.radius>0.&&d.radius<=40.,"collider.radius",id,"Radius outside (0,40]")}
            if let Some(d)=&c.camera{
                if let Some(g)=d.grade{if let Err(msg)=g.validate(){check(false,"camera.grade",id,&msg)}}
                if let Some(o)=d.optics{if let Err(msg)=o.compile(d.fov,1.){check(false,"camera.optics",id,&msg)}}
                check(d.fov>=10.&&d.fov<=100.&&d.target.iter().all(|v|v.abs()<500.),"camera.bounds",id,"Invalid camera target or field of view")}
            if let Some(v)=&c.visual{if let Err(message)=v.validate(self){check(false,"visual.invalid",id,&message)}}
            if let Some(driver)=&c.driver{
                check(self.game.play.as_ref().is_some_and(|s|s.sdk.is_some())||(driver.pool.is_none()&&driver.bindings.is_empty()&&driver.components.is_empty()),"sdk.required",id,"Actor bindings and pools need a play.sdk contract");
                check(driver.data.to_string().len()<=4096,"driver.data",id,"Actor data is limited to 4 KiB");
            }
            if !c.extensions.is_empty() && self.game.host().is_none(){check(false,"plugin.invalid",id,"Extensions require an installed module")}
            if let Some(v)=&c.body{if let Err(message)=v.validate(){check(false,"physics.invalid",id,&message)}}
            if let Some(d)=&c.decal{
                decals+=1;
                check(d.valid(),"decal.bounds",id,"Invalid decal settings");
                check(d.surfaces().all(|s|self.assets.get(s).is_some_and(|a|a.format=="surface")),"decal.texture",id,"A decal texture or emissive map must name a surface asset");
                check(decals<=Decal::LIMIT,"decal.capacity",id,"Scene has more than 256 decals");
            }
            if let Some(d)=&c.emitter{check(matches!(d.kind.as_str(),"smoke"|"dust"|"mist"|"motes"|"embers")&&valid_color(&d.color)&&(0.0..=500.).contains(&d.rate),"emitter.bounds",id,"Invalid emitter settings");
                if let Some(config)=&d.simulation{
                    emitters+=1;slots=slots.saturating_add(config.capacity);
                    if let Err(error)=config.validate(){check(false,"emitter.simulation",id,&error)}
                    check(emitters<=crate::particles::MAX_EMITTERS&&slots<=crate::particles::MAX_CAPACITY,"emitter.capacity",id,"Limit of 128 GPU emitters and 32768 slots per scene");
                }
            }
        }
        check(lights<=256||crate::levels::config(self).is_some(),"light.capacity","scene","Scene has more than 256 local lights");
        for (id,instance) in &self.scene.instances{
            check(self.by_id(id).is_some()&&self.scene.prefabs.contains_key(&instance.prefab),"prefab.binding",id,"Missing prefab or instance");
        }
        for k in self.scene.prefabs.keys(){check(valid_id(k),"prefab.name",k,"Invalid prefab name");}
        let c=self.counts();
        check(c.groups<=MAX_GROUPS&&c.soldiers<=MAX_SOLDIERS,"scene.capacity","scene","Expected at most 96 groups and 1024 people");
        check(c.sides.iter().all(|v|*v>0),"army.empty","game.armies","All armies need members");
        for r in &self.game.requirements{check(self.kits.contains_key(r),"kit.missing",r,"Required kit not installed")}
        issues
    }
    /// Root-relative position before adding the height of the root's ground.
    pub fn position(&self,e:&Entity)->[f32;3]{
        use glam::{Vec3,Quat};
        let mut v=Vec3::from_array(e.components.transform.translation);
        let mut current=e;
        for _ in 0..32{
            let Some(parent)=current.parent.as_ref().and_then(|id|self.by_id(id))else{break};
            let tr=&parent.components.transform;
            v=Vec3::from_array(tr.translation)+Quat::from_array(tr.rotation).normalize()*v;
            current=parent;
        }
        v.to_array()
    }
    pub fn simulation_id(&self)->String{
        let items=self.scene.entities.iter().filter(|e| e.components.formation.is_some()||e.components.collider.is_some())
        .map(|e|(&e.id,e.components.formation.as_ref().map(|_|&e.name),self.position(e),&e.components.formation,&e.components.collider,&e.components.custom)).collect::<Vec<_>>();
        let gameplay=self.scene.entities.iter().filter(|e|e.components.player.is_some()||e.components.walkable.is_some()||e.components.goal.is_some()||e.components.interaction.is_some()).map(|e|(&e.id,self.position(e),&e.components.player,&e.components.goal,&e.components.interaction,&e.components.walkable,&e.components.custom)).collect::<Vec<_>>();
        let actors=self.scene.entities.iter().filter(|e|e.components.driver.is_some()||e.components.body.is_some()).map(|e|(&e.id,&e.components.transform,&e.components.driver,&e.components.body,crate::visual::signature(self,e.components.visual.as_ref()))).collect::<Vec<_>>();
        let ground=self.game.terrain.as_ref().map(|t|(&t.form,&t.water,t.seed,t.elevation,t.relief,t.wavelength,t.center,t.radius,t.shore,t.max_grade,t.wade_depth,&t.brushes,&t.field,self.game.environment.water_y));
        let base=fingerprint(&(ENGINE_API,(&self.game.play,actors),ground,gameplay,self.game.seed,self.game.tick_limit,&self.game.armies.iter().map(|a|&a.id).collect::<Vec<_>>(),items,&self.game.rules,self.battle_settings().ok()));
        let base=if let Some(host)=&self.game.passive{fingerprint(&(base,"passive.v1",host))}else{base};
        let base=crate::plugins::simulation::bind(self,base);
        let base=if let Some(h)=&self.game.terrain().hydrology{fingerprint(&(base,h))}else{base};
        let npc_entities:Vec<_>=self.scene.entities.iter().filter(|e|e.components.policy.is_some()||e.components.spot.is_some()).map(|e|(&e.id,&e.parent,&e.components.transform,&e.components.policy,&e.components.spot)).collect();
        let base=if !npc_entities.is_empty(){fingerprint(&(base,"npc-components.v1",npc_entities))}else{base};
        if let Some(layout)=crate::levels::layout_signature(self){fingerprint(&(base,layout))}else{base}
    }
}

impl Environment{
    fn check(&self,p:&Project,check:&mut dyn FnMut(bool,&str,&str,&str)){
        let env=self;
        if let Some(a)=&env.atmosphere{
            if let Err(error)=a.validate(){check(false,"environment.atmosphere","game.environment.atmosphere",&error)}
        }
        if let Some(grade)=env.grade{
            if let Err(msg)=grade.validate(){check(false,"environment.grade","game.environment.grade",&msg)}
        }
        if let Err(error)=crate::reflections::validate(&env.reflection_probes){
            check(false,"environment.reflections","game.environment.reflectionProbes",&error)
        }
        if let Some(s)=&env.sky{
            check(s.asset.as_ref().is_none_or(|k|p.assets.get(k).is_some_and(|v|v.format=="sky")),"sky.reference","game.environment.sky","Import the sky asset before selecting it");
            check(valid_color(&s.tint)&&s.yaw.abs()<100.&&(0.0..=64.).contains(&s.brightness)&&(0.0..=64.).contains(&s.ambient),"sky.parameters","game.environment.sky","Sky tint, orientation or radiance out of range");
        }
        check((0.0..=10.).contains(&env.sun_strength)&&(0.1..=4.).contains(&env.exposure)&&(0.0..=2.).contains(&env.vegetation)&&(0.0..=4.).contains(&env.fog)&&crate::climate::light::valid_direction(env.sun)&&env.wind.abs()<=10.&&(0.0..=1.).contains(&env.rain)&&(0.0..=1.).contains(&env.clouds)&&env.water_y.abs()<=10.&&(0.0..=60.).contains(&env.day_cycle),"environment.range","environment","Invalid sun, weather or exposure value");
    }
    pub(crate) fn validate_level(&self,p:&Project)->Result<()>{
        let mut result=Ok(());
        self.check(p,&mut |ok,_,_,message|if !ok {result=Err(message.to_owned())});
        result
    }
}
