//! Language-independent rendering extension ABI. No game-specific binding or stage.
use crate::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap as Map, BTreeSet as Set};
#[cfg(feature = "compiler")]
mod compiler;
mod coverage;
#[cfg(feature = "compiler")]
pub use compiler::Checked;
pub mod illumination;
pub mod order;
pub mod deformation;
pub mod variant;
pub mod terrain;

pub const ABI: u32 = 1;
pub const CAPABILITIES: &[&str] = &[
    "gpu.compute",
    "gpu.render",
    "gpu.storage",
    "gpu.frame",
    "gpu.scene",
    "gpu.terrain",
    "gpu.particles",
    "gpu.channels",
    "gpu.materials",
    deformation::GRANT,
];
/// Returns the exact cooked layer ID, and the response/albedo selector.
pub fn material(input:&str)->Option<(&str,bool)>{
    let (prefix,layer)=input.split_once(':')?;
    if !matches!(prefix,"@albedo"|"@response")||layer.is_empty()||layer.len()>160||
        !layer.bytes().all(|c|c.is_ascii_alphanumeric()||b"-_./".contains(&c)){return None}
    Some((layer,prefix=="@response"))
}
pub const MAX_BYTES: u64 = 16 * 1024 * 1024 * 1024;
pub const MAX_INVOCATIONS: u64 = 16 * 1024 * 1024 * 1024;
pub const MAX_VERTICES: u64 = 2 * 1024 * 1024 * 1024;
pub const MAX_PASSES: usize = 128;
pub const MAX_RESOURCES: usize = 4096;
/// `maxComputeWorkgroupStorageSize` that every WebGPU device offers. A graph
/// cannot ask for more, so more would build here and fail on some players.
pub const WORKGROUP_BYTES: u64 = 16384;
pub const FRAME_BYTES: u64 = 400;
pub const PARAMS_BYTES: u64 = crate::params::GPU_PARAMS_BYTES;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Graph {
    pub abi: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<order::Order>,
    #[serde(default,skip_serializing_if="Map::is_empty")]
    pub deformations: Map<String,deformation::Stream>,
    pub budget: Budget,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub resources: Map<String, Resource>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub shaders: Map<String, String>,
    pub passes: Vec<Pass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product_variant: Option<variant::ProductVariant>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Budget {
    pub bytes: u64,
    pub invocations: u64,
    pub vertices: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Resource {
    Buffer {
        bytes: u32,
        format: Element,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<String>,
        /// Optional read-only initializer from a pinned project cook.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        product: Option<String>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        data: String,
    },
    Particles {
        capacity: u32,
    },
    Terrain {
        origin: [i32; 2],
        spacing_mm: u32,
        extent: [u32; 2],
        /// Signed millimetres for absent ground only. Omission retains
        /// historical numeric samples and the exact old manifest bytes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        missing_elevation_mm: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin_channel: Option<terrain::OriginChannel>,
    },
    Texture {
        extent: [u32; 2],
        format: Format,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Element {
    F32,
    U32,
    I32,
    Vec2f,
    Vec2u,
    Vec4f,
    Vec4u,
    Atomic,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Rgba16Float,
    Rgba8Unorm,
    R32Float,
}
impl Element {
    pub fn stride(self) -> u32 {
        match self {
            Self::Vec2f | Self::Vec2u => 8,
            Self::Vec4f | Self::Vec4u => 16,
            _ => 4,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::F32 => "f32",
            Self::U32 => "u32",
            Self::I32 => "i32",
            Self::Vec2f => "vec2f",
            Self::Vec2u => "vec2u",
            Self::Vec4f => "vec4f",
            Self::Vec4u => "vec4u",
            Self::Atomic => "atomic<u32>",
        }
    }
}
impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Self::Rgba16Float => "rgba16float",
            Self::Rgba8Unorm => "rgba8unorm",
            Self::R32Float => "r32float",
        }
    }
    pub fn stride(self) -> u64 {
        if self == Self::Rgba16Float { 8 } else { 4 }
    }
}
impl Resource {
    pub fn bytes(&self) -> u64 {
        match *self {
            Self::Buffer { bytes, .. } => bytes as u64,
            Self::Particles { capacity } => capacity as u64 * 64,
            Self::Terrain { extent: [x, y], .. } => (x as u64 * y as u64).saturating_mul(4),
            Self::Texture {
                extent: [x, y],
                format,
            } => (x as u64 * y as u64).saturating_mul(format.stride()),
        }
    }
    pub fn read_only(&self) -> bool {
        matches!(
            self,
            Self::Terrain { .. }
                | Self::Buffer { product: Some(_), .. }
                | Self::Buffer {
                    channel: Some(_),
                    ..
                }
        )
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    Init,
    Update,
    Compute,
    Particle,
    Draw,
    Post,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum Access {
    #[default]
    Read,
    ReadWrite,
    Write,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum Blend {
    #[default]
    Replace,
    Alpha,
    Add,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum Depth {
    #[default]
    None,
    Test,
    Write,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Binding {
    pub name: String,
    pub resource: String,
    #[serde(default)]
    pub access: Access,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pass {
    pub id: String,
    pub stage: Stage,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub shader: String,
    #[serde(default)]
    pub params: [u32; 4],
    #[serde(default)]
    pub bindings: Vec<Binding>,
    #[serde(default)]
    pub groups: [u32; 3],
    #[serde(default)]
    pub workgroup: [u32; 3],
    #[serde(default)]
    pub vertices: u32,
    #[serde(default = "one")]
    pub instances: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_rows: Option<InstanceRows>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vertex_rows: Option<VertexRows>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub lighting: Option<illumination::Lighting>,
    #[serde(default)]
    pub depth: Depth,
    #[serde(default)]
    pub blend: Blend,
}
fn one() -> u32 {
    1
}
/// Draw committed simulation records without a GPU readback. A fixed
/// layer width preserves the shader's instance_index addressing convention.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstanceRows {
    pub resource: String,
    pub stride: u32,
    #[serde(default = "one")]
    pub layers: u32,
}
impl InstanceRows {
    /// Only called after graph validation. A partial row cannot enable an instance.
    pub fn count_per_layer(&self, instances: u32, used: usize) -> u32 {
        (used / self.stride as usize).min((instances / self.layers) as usize) as u32
    }
}
/// Count complete triangles from an immutable project buffer. The signed
/// draw limit still applies to both defaults and replacement payloads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VertexRows {
    pub resource: String,
    pub stride: u32,
    #[serde(default)]
    pub offset: u32,
}
impl VertexRows {
    pub fn count(&self, bytes:usize, limit:u32)->Result<u32>{
        if self.stride==0 || self.stride%4!=0 || self.offset%4!=0{
            return Err("vertexRows needs a positive stride and word-aligned offset and stride".into())
        }
        if bytes==0{return Ok(0)}
        let n=bytes.checked_sub(self.offset as usize).ok_or("vertexRows header exceeds payload")?;
        let vertices=n/self.stride as usize;
        if n % self.stride as usize != 0 || vertices % 3 != 0 || vertices > limit as usize {
            return Err(format!("vertexRows needs complete triangles within {limit} vertices"))
        }
        Ok(vertices as u32)
    }
}
impl Pass {
    pub fn compute(&self) -> bool {
        !matches!(self.stage, Stage::Draw | Stage::Post)
    }
    pub fn requests(&self, key: &str) -> bool {
        self.bindings.iter().any(|b| b.resource == key)
    }
}
/// This is the complete host-visible block for graph ABI 1. Its layout is
/// independent of both the private Frame and the plugin's source language.
pub const PRELUDE: &str = r#"
struct OEFrame {
    clip:mat4x4f, previous:mat4x4f, inverseClip:mat4x4f,
    eye:vec4f, sun:vec4f, weather:vec4f, storm:vec4f,
    screen:vec4f, clock:vec4f, ids:vec4u, sky:vec4f, tint:vec4f,
    solar:vec4f, lunar:vec4f, direct:vec4f, aerial:vec4f,
}
struct OEParticle {
    positionAge:vec4f, velocityLife:vec4f, color:vec4f, data:vec4f,
}
struct OESurface {
    @location(0) color:vec4f, @location(1) motion:vec4f,
}
@group(0) @binding(0) var<uniform> oe:OEFrame;
fn oe_uv(clip:vec4f)->vec2f{
    return clip.xy/max(0.000001,clip.w)*vec2f(0.5,-0.5)+0.5;
}
fn oe_ray(uv:vec2f)->vec3f{
    let near=oe.inverseClip*vec4f(uv*vec2f(2.,-2.)+vec2f(-1.,1.),.5,1.);
    return normalize(near.xyz/near.w-oe.eye.xyz);
}
fn oe_sky_uv(direction:vec3f,size:vec2f)->vec2f{
    let t=vec2f((1.-dot(direction,oe.sun.xyz))*.5,direction.y);
    return (.5+sqrt(clamp(t,vec2f(0.),vec2f(1.)))*(size-1.))/size;
}
fn oe_sample_sky(dome:texture_2d<f32>,filtering:sampler,direction:vec3f,lod:f32)->vec3f{
    let d=normalize(direction);
    let size=vec2f(textureDimensions(dome,0));
    if oe.sky.x<.5{
        return textureSampleLevel(dome,filtering,oe_sky_uv(d,size),0.).rgb;
    }
    if oe.sky.x<1.5{return oe.tint.rgb;}
    let level=clamp(lod,0.,f32(textureNumLevels(dome)-1u));
    let edge=(.5*exp2(ceil(level)))/size.y;
    let uv=vec2f(.5+atan2(d.z,d.x+.000001)*.159154943+oe.sky.y,
        clamp(acos(clamp(d.y,-1.,1.))*.318309886,edge,1.-edge));
    let encoded=textureSampleLevel(dome,filtering,uv,level).rgb;
    return (exp2(encoded*15.)-1.)*(1./512.)*oe.tint.rgb;
}
fn oe_aerial_transmittance(origin:vec3f,point:vec3f)->f32{
    let h=max(vec2f(0.),vec2f(origin.y,point.y)-oe.aerial.z)/max(.001,oe.aerial.y);
    let span=abs(h.y-h.x);
    let density=exp(-min(h.x,h.y))*select(1.-span*.5,(1.-exp(-span))/max(.0001,span),span>.001);
    return exp(-distance(origin,point)*(oe.aerial.x*density+oe.aerial.w));
}
fn oe_surface(rgb:vec3f,position:vec3f,prior:vec3f,reactivity:f32)->OESurface{
    let delta=oe_uv(oe.clip*vec4f(position,1.))-oe_uv(oe.previous*vec4f(prior,1.));
    return OESurface(vec4f(clamp(rgb,vec3f(0.),vec3f(65000.)),distance(position,oe.eye.xyz)),
        vec4f(delta,clamp(reactivity,0.,1.),0.));
}
"#;
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Estimate {
    pub bytes: u64,
    pub vertices: u64,
    pub invocations: u64,
    pub source_bytes: usize,
    pub scene_copies: u32,
    pub depth_copies: u32,
    pub normal_bytes_per_pixel: u32,
    pub id_bytes_per_pixel: u32,
    pub material_id_bytes_per_pixel: u32,
    #[serde(skip_serializing_if="is_zero_bytes")]
    pub deformation_history_bytes: u64,
    #[serde(skip_serializing_if="is_zero_bytes")]
    pub lighting_bytes: u64,
}
fn is_zero_bytes(v:&u64)->bool{*v==0}
fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.as_bytes()[0].is_ascii_alphabetic()
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}
fn decode(text: &str) -> Result<Vec<u8>> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    if text.len() > 1_400_000 {
        return Err("initial buffer too large".into());
    }
    STANDARD
        .decode(text)
        .map_err(|_| "expected standard base64 data".into())
}
impl Resource {
    pub fn initial(&self) -> Result<Vec<u8>> {
        match self {
            Self::Buffer { data, .. } => decode(data),
            _ => Ok(vec![]),
        }
    }
    fn check(&self, channels: &Map<String, u32>) -> Result<()> {
        if !(4..=32 * 1024 * 1024).contains(&self.bytes()) {
            return Err("resource must use 4 B to 32 MiB".into());
        }
        match self {
            Self::Buffer {
                bytes,
                format,
                channel,
                product,
                data,
            } => {
                if bytes % format.stride() != 0 {
                    return Err("buffer size must be a whole number of elements".into());
                }
                if let Some(id) = product {
                    if !identifier(id) || matches!(id.as_str(), "source" | "config")
                        || *format == Element::Atomic || channel.is_some() {
                        return Err("a project product needs a named, non-atomic buffer without a channel".into());
                    }
                }
                if let Some(name) = channel {
                    let max = *channels.get(name).ok_or("unknown simulation channel")?;
                    if max == 0 || max > *bytes || !data.is_empty() || *format == Element::Atomic {
                        return Err("simulation channel needs a read-only buffer of at least its declared length".into());
                    }
                } else if !data.is_empty() {
                    let v = decode(data)?;
                    if v.len() % 4 != 0 || v.len() > *bytes as usize {
                        return Err("initial data must fit and be word aligned".into());
                    }
                }
            }
            Self::Particles { capacity } => {
                if *capacity > 262144 {
                    return Err("particle capacity exceeds 262144".into());
                }
            }
            Self::Texture { extent, .. } => {
                if !extent.iter().all(|x| (1..=4096).contains(x)) {
                    return Err("texture dimensions must be 1..4096".into());
                }
            }
            Self::Terrain { origin_channel, .. } => {
                self.check_grid()?;
                if let Some(source) = origin_channel {
                    source.check(channels)?;
                }
            }
        }
        Ok(())
    }
}
pub fn validate(
    graph: &Graph,
    requested: &Set<String>,
    grants: &Set<String>,
    channels: &Map<String, u32>,
) -> Result<()> {
    let estimate = graph.structure(requested, grants, channels)?;
    #[cfg(feature = "compiler")]
    graph.compile()?;
    let _ = estimate;
    Ok(())
}
impl Graph {
    pub fn structure(
        &self,
        requested: &Set<String>,
        grants: &Set<String>,
        channels: &Map<String, u32>,
    ) -> Result<Estimate> {
        let require = |name: &str| {
            if requested.contains(name) && grants.contains(name) {
                Ok(())
            } else {
                Err(format!("{name} must be requested and granted"))
            }
        };
        require("gpu.frame")?;
        let budget = &self.budget;
        if self.abi != ABI
            || (self.passes.is_empty() && self.deformations.is_empty())
            || self.passes.len() > MAX_PASSES
            || self.resources.len() > MAX_RESOURCES
            || self.shaders.len() > MAX_PASSES
        {
            return Err(format!(
                "graph ABI 1 expects 1..{MAX_PASSES} passes and up to {MAX_RESOURCES} resources and {MAX_PASSES} shaders"
            ));
        }
        order::validate(self)?;
        if budget.bytes > MAX_BYTES
            || budget.invocations > MAX_INVOCATIONS
            || budget.vertices > MAX_VERTICES
        {
            return Err("graph declares excessive memory, compute or vertex budgets".into());
        }
        let mut estimate = Estimate {
            bytes: FRAME_BYTES,
            ..Estimate::default()
        };
        if self.passes.iter().any(|p|p.lighting.is_some()){
            estimate.lighting_bytes = illumination::FRAME_BYTES;
            if self.passes.iter().any(|p|p.lighting.is_some_and(|l|l.atmosphere)){
                estimate.lighting_bytes += illumination::ATMOSPHERE_BYTES;
            }
            estimate.bytes += estimate.lighting_bytes;
        }
        let mut moving_cells = 0;
        let mut product_names = Set::new();
        for (id, item) in &self.resources {
            require("gpu.storage")?;
            if let Resource::Buffer {product: Some(name), ..} = item {
                require("config.read")?;
                if !product_names.insert(name) {
                    return Err(format!("{id}: duplicate buffer product {name}"));
                }
            }
            if !identifier(id) {
                return Err(format!("invalid resource name {id}"));
            }
            item.check(channels).map_err(|e| format!("{id}: {e}"))?;
            estimate.bytes += item.bytes();
            match item {
                Resource::Particles { .. } => require("gpu.particles")?,
                Resource::Terrain { origin_channel, .. } => {
                    require("gpu.terrain")?;
                    if origin_channel.is_some() {
                        require("gpu.channels")?;
                        moving_cells += item.moving_cells();
                        if moving_cells > terrain::MAX_CELLS {
                            return Err(format!("moving terrain resources exceed {} cells per plugin", terrain::MAX_CELLS));
                        }
                    }
                }
                Resource::Buffer {
                    channel: Some(_), ..
                } => require("gpu.channels")?,
                _ => (),
            }
        }
        let mut pass_ids = Set::new();
        let mut used = Set::new();
        if !self.deformations.is_empty(){
            require(deformation::GRANT)?;
            estimate.deformation_history_bytes=deformation::check(self,&mut used)?;
            estimate.bytes+=estimate.deformation_history_bytes;
        }
        let mut shader_ids = Set::new();
        let mut rendering = false;
        let mut initializing = true;
        for p in &self.passes {
            let id = &p.id;
            if !identifier(id) || !pass_ids.insert(id) {
                return Err(format!("invalid or duplicate pass {id}"));
            }
            let src = self.source(p)?;
            if !p.shader.is_empty() {
                shader_ids.insert(&p.shader);
            }
            if src.is_empty() || src.len() > 96 * 1024 || p.bindings.len() > 24 {
                return Err(format!("{id}: shader or bindings out of range"));
            }
            estimate.source_bytes += src.len();
            if p.stage == Stage::Init && !initializing {
                return Err(format!("{id}: init passes must come first"));
            }
            initializing &= p.stage == Stage::Init;
            if let Some(rows) = &p.vertex_rows {
                let Some(res @ Resource::Buffer {product:Some(_), bytes, ..})=self.resources.get(&rows.resource) else {
                    return Err(format!("{id}: vertexRows requires a project product buffer"));
                };
                if p.stage != Stage::Draw || !p.requests(&rows.resource) ||
                    u64::from(rows.offset)+u64::from(rows.stride)*u64::from(p.vertices)>u64::from(*bytes){
                    return Err(format!("{id}: vertexRows needs a draw within the bound buffer"));
                }
                rows.count(res.initial()?.len(),p.vertices).map_err(|e|format!("{id}: {e}"))?;
            }
            if let Some(rows) = &p.instance_rows {
                let Some(Resource::Buffer {channel: Some(_), bytes, ..}) = self.resources.get(&rows.resource) else {
                    return Err(format!("{id}: instanceRows requires a buffer bound to a simulation channel"));
                };
                if p.stage != Stage::Draw || !(1..=8).contains(&rows.layers)
                    || p.instances % rows.layers != 0 || rows.stride == 0 || rows.stride % 4 != 0
                    || p.instances / rows.layers > *bytes / rows.stride {
                    return Err(format!("{id}: instanceRows needs a draw, 1..8 equal layers and a word-aligned stride fitting the declared instance cap"));
                }
                used.insert(rows.resource.as_str());
            }
            if p.compute() {
                require("gpu.compute")?;
                if rendering
                    || p.vertices != 0
                    || p.instances != 1
                    || p.depth != Depth::None
                    || p.blend != Blend::Replace
                {
                    return Err(format!("{id}: compute before draw with no raster options"));
                }
                let size = p.workgroup.map(u64::from);
                if size.iter().any(|v| !(1..=256).contains(v))
                    || size[2] > 64
                    || size.iter().product::<u64>() > 256
                    || p.groups.iter().any(|v| !(1..=65535).contains(v))
                {
                    return Err(format!("{id}: invalid workgroup shape or dispatch count"));
                }
                estimate.invocations = estimate.invocations.saturating_add(
                    p.groups.iter().map(|x| *x as u64).product::<u64>()
                        * size.iter().product::<u64>(),
                );
            } else {
                require("gpu.render")?;
                rendering = true;
                if p.groups != [0; 3]
                    || p.workgroup != [0; 3]
                    || p.vertices == 0
                    || p.vertices % 3 != 0
                    || p.instances == 0
                    || (p.stage == Stage::Post
                        && (p.depth != Depth::None
                            || p.vertices != 3
                            || p.instances != 1
                            || p.blend != Blend::Replace))
                {
                    return Err(format!(
                        "{id}: draw triangle lists or a single post triangle without depth"
                    ));
                }
                estimate.vertices = estimate
                    .vertices
                    .saturating_add(p.vertices as u64 * p.instances as u64);
            }
            let mut names = Set::new();
            let mut indices = Set::new();
            let (mut nbuf, mut nread, mut nwrite, mut particle) = (0, 0, 0, false);
            if p.lighting.is_some() {
                require("gpu.scene")?;
                p.validate_lighting()?;
                for input in p.scene_inputs() {
                    use illumination::Input::*;
                    match input {
                        Near | Far | Atlas => nread += 1,
                        Occluders => nbuf += 1,
                        _ => (),
                    }
                }
            }
            for b in &p.bindings {
                let r = b.resource.as_str();
                if !identifier(&b.name) || !names.insert(&b.name) || !indices.insert(r) {
                    return Err(format!(
                        "{id}: duplicate name or resource, or invalid identifier {}",
                        b.name
                    ));
                }
                let mode = b.access;
                if mode != Access::Read && !p.compute() {
                    return Err(format!("{id}: storage writes require a compute pass"));
                }
                if r.starts_with('@') {
                    if mode != Access::Read {
                        return Err(format!("{id}: host bindings are read-only"));
                    }
                    match r {
                        "@clamp" | "@repeat" => (),
                        "@params" => nbuf += 1,
                        input if material(input).is_some()=>{require("gpu.materials")?;nread+=1;},
                        "@scene" | "@sky" | "@depth" | "@normals" | "@ids" | "@materialIds" => {
                            require("gpu.scene")?;
                            nread += 1;
                        }
                        _ => return Err(format!("{id}: unknown host input {r}")),
                    }
                    continue;
                }
                let resource = self
                    .resources
                    .get(r)
                    .ok_or_else(|| format!("{id}: missing resource {r}"))?;
                used.insert(r);
                if resource.read_only() && mode != Access::Read {
                    return Err(format!("{id}: {r} belongs to the host"));
                }
                match resource {
                    Resource::Texture { .. } => match mode {
                        Access::Read => nread += 1,
                        Access::Write => nwrite += 1,
                        _ => {
                            return Err(format!(
                                "{id}: texture writes require distinct inputs and outputs"
                            ));
                        }
                    },
                    _ => {
                        if matches!(
                            resource,
                            Resource::Buffer {
                                format: Element::Atomic,
                                ..
                            }
                        ) && mode != Access::ReadWrite
                        {
                            return Err(format!("{id}: atomics require readWrite"));
                        }
                        if mode == Access::Write {
                            return Err(format!("{id}: use readWrite for a buffer"));
                        }
                        particle |= matches!(resource, Resource::Particles { .. })
                            && mode == Access::ReadWrite;
                        nbuf += 1;
                    }
                }
            }
            if p.stage == Stage::Particle && !particle {
                return Err(format!("{id}: particle pass requires writable particles"));
            }
            if nbuf > 8 || nread > 16 || nwrite > 4 {
                return Err(format!("{id}: WebGPU binding limit exceeded"));
            }
        }
        if let Some(spec) = &self.product_variant {
            for alt in spec.absent.values() {
                shader_ids.insert(&alt.shader);
                // The package pays for both source paths. Omitted bindings
                // never give credit toward the full graph's admission.
                estimate.source_bytes += self.shaders.get(&alt.shader).map_or(0, String::len);
            }
        }
        if used.len() != self.resources.len()
            || shader_ids.len() != self.shaders.len()
            || self.shaders.keys().any(|v| !identifier(v))
        {
            return Err("unused resource or shader, or invalid shader name".into());
        }
        if estimate.bytes > budget.bytes
            || estimate.invocations > budget.invocations
            || estimate.vertices > budget.vertices
            || estimate.source_bytes > 2 * 1024 * 1024
        {
            return Err(format!(
                "graph over budget ({} bytes, {} compute invocations, {} vertices, {} WGSL bytes)",
                estimate.bytes, estimate.invocations, estimate.vertices, estimate.source_bytes
            ));
        }
        estimate.scene_copies = self.passes.iter().any(|p| p.requests("@scene")) as u32;
        estimate.depth_copies = self.passes.iter().any(|p| p.requests("@depth")) as u32;
        estimate.normal_bytes_per_pixel = 4*self.passes.iter().any(|p| p.requests("@normals")) as u32;
        estimate.id_bytes_per_pixel = 4*self.passes.iter().any(|p| p.requests("@ids")) as u32;
        estimate.material_id_bytes_per_pixel = 4*self.passes.iter().any(|p| p.requests("@materialIds")) as u32;
        if let Some(other) = self.absent_graph()? {
            other.structure(requested, grants, channels)
                .map_err(|e| format!("productVariant absent: {e}"))?;
        }
        Ok(estimate)
    }
    fn source<'a>(&'a self, p: &'a Pass) -> Result<&'a str> {
        match (p.source.is_empty(), p.shader.is_empty()) {
            (false, true) => Ok(&p.source),
            (true, false) => self
                .shaders
                .get(&p.shader)
                .map(String::as_str)
                .ok_or_else(|| format!("{}: shader {} not found", p.id, p.shader)),
            _ => Err(format!("{} requires exactly one of source or shader", p.id)),
        }
    }
    pub fn wgsl(&self, p: &Pass) -> Result<String> {
        let mut text = PRELUDE.to_owned();
        if p.requests("@normals") {
            text.push_str(r#"
fn oe_scene_normal(code:vec4f)->vec3f {
    if code.a<.5{return vec3f(0.);}
    let n=code.xyz*2.-1.;
    return n*inverseSqrt(max(dot(n,n),1e-12));
}
"#);
        }
        let [a, b, c, d] = p.params;
        text.push_str(&format!("const oe_params=vec4u({a}u,{b}u,{c}u,{d}u);\n"));
        for (i, entry) in p.bindings.iter().enumerate() {
            let r = &entry.resource;
            let mode = entry.access;
            let label = &entry.name;
            let binding = i + 1;
            text.push_str(&format!("@group(0) @binding({binding}) "));
            let field = match r.as_str() {
                input if material(input).is_some()=>format!("var {label}:texture_2d<f32>"),
                "@scene" | "@sky" | "@normals" => format!("var {label}:texture_2d<f32>"),
                "@ids" | "@materialIds" => format!("var {label}:texture_2d<u32>"),
                "@depth" => format!("var {label}:texture_depth_2d"),
                "@clamp" | "@repeat" => format!("var {label}:sampler"),
                "@params" => format!("var<storage,read> {label}:array<vec4f>"),
                _ => {
                    let resource = self.resources.get(r).ok_or("binding resource missing")?;
                    let qualifier = if mode == Access::Read {
                        "read"
                    } else {
                        "read_write"
                    };
                    let storage =
                        |ty: &str| format!("var<storage,{qualifier}> {label}:array<{ty}>");
                    match resource {
                        Resource::Particles { .. } => storage("OEParticle"),
                        Resource::Buffer { format, .. } => storage(format.name()),
                        Resource::Terrain { .. } => storage("f32"),
                        Resource::Texture { format, .. } => {
                            if mode == Access::Write {
                                format!("var {label}:texture_storage_2d<{},write>", format.name())
                            } else {
                                format!("var {label}:texture_2d<f32>")
                            }
                        }
                    }
                }
            };
            text.push_str(&field);
            text.push_str(";\n");
        }
        p.add_lighting(&mut text);
        expand(self.source(p)?, &mut text)?;
        Ok(text)
    }
}
/// Bounded straight-line expansion is also used by the web player. A named
/// local constant lets a kernel use the iteration number without text substitution.
fn expand(source: &str, dest: &mut String) -> Result<()> {
    let mut repeat = None;
    for line in source.lines() {
        if let Some(spec) = line.trim().strip_prefix("// oe:repeat ") {
            let mut words = spec.split_whitespace();
            let count = words
                .next()
                .and_then(|x| x.parse::<u32>().ok())
                .filter(|n| (1..=64).contains(n))
                .ok_or("repeat count must be 1..64")?;
            let name = words
                .next()
                .filter(|n| identifier(n))
                .ok_or("repeat requires an index name")?;
            if words.next().is_some() || repeat.is_some() {
                return Err("nested or malformed repeat".into());
            }
            repeat = Some((count, name, String::new()));
        } else if line.trim() == "// oe:end" {
            let (count, name, body) = repeat.take().ok_or("unexpected repeat end")?;
            for i in 0..count {
                dest.push_str(&format!("{{const {name}={i}u;\n{body}}}\n"))
            }
        } else if let Some((_, _, body)) = &mut repeat {
            body.push_str(line);
            body.push('\n')
        } else {
            dest.push_str(line);
            dest.push('\n');
        }
    }
    if repeat.is_some() {
        return Err("unterminated repeat".into());
    }
    Ok(())
}
/// Project-wide pass count bounded by the `u128` bitmask in `order.rs`.
pub const TOTAL_PASSES: usize = 128;
pub fn check_totals<'a>(graphs: impl Iterator<Item = &'a Graph>) -> Result<()> {
    let (mut bytes, mut dispatch, mut vertices, mut passes) = (0u64, 0u64, 0u64, 0usize);
    let mut history=0;
    let mut moving_cells = 0_u64;
    for g in graphs {
        for resource in g.resources.values() {
            moving_cells = moving_cells.saturating_add(resource.moving_cells());
            if moving_cells > terrain::MAX_PROJECT_CELLS {
                return Err(format!("combined moving terrain exceeds {} cells", terrain::MAX_PROJECT_CELLS));
            }
        }
        if !g.deformations.is_empty(){
            history+=deformation::check(g,&mut Set::new())?;
            if history>deformation::MAX_HISTORY_BYTES{return Err(format!("combined deformation history exceeds {} bytes", deformation::MAX_HISTORY_BYTES))}
        }
        bytes = bytes.saturating_add(g.budget.bytes);
        dispatch = dispatch.saturating_add(g.budget.invocations);
        vertices = vertices.saturating_add(g.budget.vertices);
        passes += g.passes.len();
        if bytes > MAX_BYTES * 2
            || dispatch > MAX_INVOCATIONS * 2
            || vertices > MAX_VERTICES * 2
            || passes > TOTAL_PASSES
        {
            return Err(format!(
                "combined GPU budgets exceed {} bytes, {} invocations, {} vertices or {TOTAL_PASSES} passes",
                MAX_BYTES * 2, MAX_INVOCATIONS * 2, MAX_VERTICES * 2
            ));
        }
    }
    Ok(())
}

#[cfg(all(test, feature = "compiler"))]
mod tests;
#[cfg(all(test,feature="compiler"))]
mod variant_tests;
