//! Optional scene-light queries. Bindings follow all authored bindings. The
//! public ABI never exposes the private frame or requires a second light list.
use super::{Deserialize, Pass, Result, Serialize};

pub const FRAME_BYTES: u64 = 1200;
pub const ATMOSPHERE_BYTES: u64 = 80 + 32 * crate::climate::field::LIMIT as u64;
pub const ATMOSPHERE: &str = include_str!("illumination/atmosphere.wgsl");
pub const PROXY_VISITS: u32 = 128;
pub const LOCAL: &str = include_str!("illumination/local.wgsl");
pub const SUN: &str = include_str!("illumination/sun.wgsl");
pub const NATIVE_LOCAL: &str = concat!(
    include_str!("illumination/local.wgsl"),
    "\n",
    include_str!("../../../player/src/shaders/sources.wgsl"),
    "\n",
    include_str!("../../../player/src/shaders/trace_walk.wgsl")
);
pub const NATIVE_SUN: &str = concat!(
    include_str!("illumination/sun.wgsl"),
    "\n",
    include_str!("../../../player/src/shaders/light.wgsl"),
    "\n",
    include_str!("../../../player/src/shaders/area.wgsl")
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Lighting {
    pub version: u32,
    #[serde(default)]
    pub directional: bool,
    #[serde(default)]
    pub local: bool,
    #[serde(default,skip_serializing_if="std::ops::Not::not")]
    pub atmosphere: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Frame,
    Filter,
    Near,
    Far,
    Sources,
    Tiles,
    Occluders,
    Atlas,
    Atmosphere,
}

impl Input {
    fn declaration(self) -> &'static str {
        match self {
            Self::Atmosphere => "var<uniform> oe_air_grid:OEAirGrid",
            Self::Frame => "var<uniform> oe_lighting:OELighting",
            Self::Filter => "var oe_shadow_compare:sampler_comparison",
            Self::Near => "var oe_shadow_a:texture_depth_2d",
            Self::Far => "var oe_shadow_b:texture_depth_2d",
            Self::Sources => "var<uniform> oe_lamps:array<OESceneLamp,64>",
            Self::Tiles => "var<uniform> oe_tiles:array<OELightTile,256>",
            Self::Occluders => "var<storage,read> oe_nodes:array<OESceneNode>",
            Self::Atlas => "var oe_atlas:texture_depth_2d_array",
        }
    }
}
impl Pass {
    pub fn scene_inputs(&self) -> impl Iterator<Item = Input> {
        use Input::*;
        self.lighting.into_iter().flat_map(|l| {
            [Frame, Filter, Near, Far, Sources, Tiles, Occluders, Atlas, Atmosphere]
                .into_iter()
                .filter(move |s| match s {
                    Atmosphere => l.atmosphere,
                    Frame | Filter => l.local || l.directional,
                    Near | Far => l.directional,
                    _ => l.local,
                })
        })
    }
    pub(super) fn validate_lighting(&self) -> Result<()> {
        if let Some(l) = self.lighting {
            if self.compute() {
                return Err(format!(
                    "{}: lighting requires a draw or post pass",
                    self.id
                ));
            }
            if l.version != 1 || !(l.directional || l.local || l.atmosphere) {
                return Err(format!(
                    "{}: lighting version 1 requires directional, local or atmosphere",
                    self.id
                ));
            }
        }
        Ok(())
    }
    pub(super) fn add_lighting(&self, code: &mut String) {
        let Some(l) = self.lighting else { return };
        code.push_str(
            r#"
struct OELighting {
    nearClip:mat4x4f, farClip:mat4x4f, pitch:vec4f, counts:vec4u,
    shadowSlots:array<vec4u,16>, shadowClip:array<mat4x4f,12>, shadowPitch:vec4f,
}
"#,
        );
        for (i, input) in self.scene_inputs().enumerate() {
            let slot = 1 + self.bindings.len() + i;
            code.push_str(&format!(
                "@group(0) @binding({slot}) {};\n",
                input.declaration()
            ));
        }
        if l.atmosphere {
            code.push_str(ATMOSPHERE);
        }
        if l.directional {
            code.push_str(SUN);
            code.push_str(
                r#"
fn oe_shadow_visibility(p:vec3f,n:vec3f)->f32{
    return oe_cascade_visibility(p,n,oe.sun.xyz,oe_lighting.counts.z==0u,
        oe_lighting.nearClip,oe_lighting.farClip,oe_lighting.pitch.xy);
}
"#,
            );
        }
        if l.local {
            code.push_str(&format!("const oe_visit_limit={PROXY_VISITS}u;\n"));
            code.push_str(LOCAL);
            code.push_str(include_str!("illumination/query.wgsl"));
        }
    }
}
