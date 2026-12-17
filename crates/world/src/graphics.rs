//! Portable render graph descriptions. Authored WGSL is a bounded function
//! body. The engine owns all bindings, stage inputs, invocations and stores.
use crate::{Result, valid_id};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
#[cfg(feature = "compiler")]
mod validate;
mod schedule;
pub use schedule::{Plan, Resource};

pub const MAX_SCREEN_PASSES: usize = 4;
pub const MAX_MATERIALS: usize = 4;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Graph {
    pub version: u32,
    pub budget: Budget,
    /// Reference allocation mode for a byte-for-byte comparison against reuse.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dedicated: bool,
    #[serde(default)]
    pub materials: Vec<Material>,
    #[serde(default)]
    pub passes: Vec<Pass>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Budget {
    /// Maximum internal target extent. A larger target retains the base pass.
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    pub operations_per_pixel: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Material {
    pub id: String,
    /// Selected visual entities. The terrain has a separate selector.
    #[serde(default)]
    pub entities: Vec<String>,
    #[serde(default)]
    pub terrain: bool,
    #[serde(default)]
    pub params: [f32; 4],
    pub source: String,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    Compute,
    Post,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pass {
    pub id: String,
    pub stage: Stage,
    /// Primary and optionally auxiliary image. "scene" is the resolved
    /// linear scene before temporal AA and display transfer.
    pub inputs: Vec<String>,
    pub output: String,
    #[serde(default)]
    pub params: [f32; 4],
    pub source: String,
}

pub const SURFACE: &str = r#"
struct SurfaceInput {
    base:vec3f, normal:vec3f, position:vec3f, uv:vec2f,
    roughness:f32, metallic:f32, seconds:f32, wetness:f32,
    params:vec4f,
}
struct SurfaceOutput {base:vec3f, roughness:f32, metallic:f32, emission:vec3f}
"#;
pub const PIXEL: &str = r#"
struct PixelInput {
    color:vec3f, layer:vec3f, uv:vec2f, size:vec2f, depth:f32, seconds:f32,
    left:vec3f, right:vec3f, up:vec3f, down:vec3f, params:vec4f,
}
"#;
fn args(v: [f32; 4]) -> String {
    format!("vec4f({:?},{:?},{:?},{:?})", v[0], v[1], v[2], v[3])
}
fn valid_program(id: &str, params: [f32; 4], source: &str) -> Result<()> {
    if !valid_id(id) || params.iter().any(|x| x.abs() > 1.0e6 || !x.is_finite()) {
        return Err(format!(
            "GPU program {id} requires a valid ID and four finite parameters within ±1e6"
        ));
    }
    if source.is_empty() || source.len() > 8192 || source.contains('@') || !source.is_ascii() {
        return Err(format!(
            "GPU program {id} requires an ASCII WGSL function body up to 8192 bytes, without bindings or attributes"
        ));
    }
    Ok(())
}
impl Graph {
    pub fn storage_bytes(&self, width: u32, height: u32) -> u64 {
        self.schedule(width,height).physical_bytes
    }
    pub fn within_profile(&self, width: u32, height: u32) -> bool {
        width <= self.budget.width
            && height <= self.budget.height
            && self.storage_bytes(width, height) <= self.budget.bytes
    }
    fn structure(&self) -> Result<()> {
        let b = &self.budget;
        if self.version != 1
            || self.materials.len() > MAX_MATERIALS
            || self.passes.len() > MAX_SCREEN_PASSES
            || self.materials.is_empty() && self.passes.is_empty()
        {
            return Err("gpu v1 needs 1..4 material and/or 1..4 screen passes".into());
        }
        if b.width == 0
            || b.height == 0
            || b.width > 4096
            || b.height > 4096
            || b.bytes > 268435456
            || b.operations_per_pixel > 2048
            || b.operations_per_pixel < 1
        {
            return Err("GPU budget is limited to 4096 per edge, 256 MiB scratch storage, 1..2048 estimated operations per pixel".into());
        }
        if !self.within_profile(b.width, b.height) {
            return Err(format!(
                "GPU scratch requires {} bytes, budget is {}",
                self.storage_bytes(b.width, b.height),
                b.bytes
            ));
        }
        let mut ids = BTreeSet::new();
        let mut slots = BTreeSet::from(["scene"]);
        for m in &self.materials {
            valid_program(&m.id, m.params, &m.source)?;
            if !ids.insert(&m.id)
                || (!m.terrain && m.entities.is_empty())
                || m.entities.len() > 4
                || m.entities.iter().any(|id| !valid_id(id))
            {
                return Err(format!(
                    "GPU material {} needs a unique id and selectors for terrain or up to four visual entities",
                    m.id
                ));
            }
        }
        for p in &self.passes {
            valid_program(&p.id, p.params, &p.source)?;
            if !ids.insert(&p.id)
                || !valid_id(&p.output)
                || !(1..=2).contains(&p.inputs.len())
                || p.inputs.iter().any(|s| !slots.contains(s.as_str()))
                || !slots.insert(&p.output)
            {
                return Err(format!(
                    "GPU pass {} needs a unique id, one or two earlier image inputs, and a new output",
                    p.id
                ));
            }
        }
        Ok(())
    }
    pub fn check(&self) -> Result<()> {
        self.structure()?;
        #[cfg(feature = "compiler")]
        self.analyze()?;
        Ok(())
    }
    pub fn check_project(&self, project: &crate::Project) -> Result<()> {
        self.check()?;
        for m in &self.materials {
            for id in &m.entities {
                if !project
                    .scene
                    .entities
                    .iter()
                    .any(|e| &e.id == id && e.components.visual.is_some())
                {
                    return Err(format!(
                        "GPU material {} references missing Visual {id}",
                        m.id
                    ));
                }
            }
        }
        Ok(())
    }
    pub fn apply_materials(&self, src: &str) -> String {
        if self.materials.is_empty() {
            return src.to_owned();
        }
        let mut code = SURFACE.to_string();
        let mut body = String::new();
        for (i, m) in self.materials.iter().enumerate() {
            code += &format!(
                "fn custom_surface_{i}(p:SurfaceInput)->SurfaceOutput{{\n{}\n}}\n",
                m.source
            );
            let land = if m.terrain { "kind==1u || " } else { "" };
            let params = args(m.params);
            body+=&format!("
    if {land}(kind>=64u&&any(f.material_ids[{i}]==vec4u(u32(v.data.x)))){{
       let sample_{i}=custom_surface_{i}(SurfaceInput(base,n,v.p,v.uv,rough,metal,f.eye.w,wetness,{params}));
       base=clamp(sample_{i}.base,vec3f(0.),vec3f(1.));
       rough=clamp(sample_{i}.roughness,.04,1.);
       metal=sat(sample_{i}.metallic);
       custom_emission+=clamp(sample_{i}.emission,vec3f(0.),vec3f(64.));
    }}\n");
        }
        code + &src.replace("// authored surface evaluation", &body)
    }
}
impl Pass {
    /// The same code generation feeds host preflight and the player. Inputs
    /// and outputs are distinct to avoid read/write hazards on all backends.
    pub fn wgsl(&self) -> String {
        let preamble = r#"
@group(0) @binding(1) var primary_image:texture_2d<f32>;
@group(0) @binding(2) var layer_image:texture_2d<f32>;
fn fetch_color(ij:vec2i,wh:vec2i)->vec3f{
    return textureLoad(primary_image,clamp(ij,vec2i(0),wh-1),0).rgb;
}
fn custom_pixel(p:PixelInput)->vec3f{
"#;
        let invoke = format!(
            "
}}
fn evaluate(ij:vec2i,wh:vec2i)->vec4f{{
   let input=textureLoad(primary_image,ij,0);
   let layer=textureLoad(layer_image,ij,0);
   let uv=(vec2f(ij)+.5)/vec2f(wh);
   let pixel=PixelInput(input.rgb,layer.rgb,uv,vec2f(wh),input.w,f.eye.w,
       fetch_color(ij-vec2i(1,0),wh),fetch_color(ij+vec2i(1,0),wh),
       fetch_color(ij-vec2i(0,1),wh),fetch_color(ij+vec2i(0,1),wh),{});
   let value=custom_pixel(pixel);
   return vec4f(select(input.rgb,value,abs(value)<vec3f(65000.)),input.w);
}}
",
            args(self.params)
        );
        let entry = match self.stage {
            Stage::Compute => {
                r#"
@group(0) @binding(3) var destination:texture_storage_2d<rgba16float,write>;
@compute @workgroup_size(8,8) fn invoke(@builtin(global_invocation_id) gid:vec3u){
    let size=textureDimensions(primary_image);
    if all(gid.xy<size){textureStore(destination,vec2i(gid.xy),evaluate(vec2i(gid.xy),vec2i(size)));}
}
"#
            }
            Stage::Post => {
                r#"
@fragment fn post(v:Quad)->@location(0) vec4f{
    return evaluate(vec2i(v.pos.xy),vec2i(textureDimensions(primary_image)));
}
"#
            }
        };
        [PIXEL, preamble, &self.source, &invoke, entry].join("\n")
    }
}
