//! Authoritative, platform-independent game data. No platform clock or renderer lives here.
pub mod schema;
pub mod geometry;
pub mod physics;
pub use physics::{Body,BodyKind,Shape,Physics,PhysicsConfig,BodyAction};
pub mod shading;
pub mod visual;
pub use visual::Visual;
pub mod sdk;
pub mod npc;
pub mod plugins;
pub mod levels;
pub mod params;
pub use params::{ParamSource,ParamSpec,ParamType,ParamValue,RuntimeParams,TriggerSpec};
pub mod sequence;
pub mod arcade;
pub mod climate;
pub mod graphics;
pub mod extension_gpu;
pub mod particles;
pub mod illumination;
pub mod reflections;
pub mod grading;
pub use arcade::*;
pub mod terrain;
pub mod ground;
pub mod water;
pub mod audio;
pub use terrain::{Terrain,Landform,Water};
pub mod navigation;
mod crowd;
mod trail;
pub use trail::*;
pub mod journey;
pub use journey::*;
pub mod battle;
pub use battle::*;
pub mod rules;
pub mod sim;
pub mod run;
pub use schema::*;
pub use navigation::*;
pub use rules::*;
pub use sim::*;
pub use run::*;

pub fn digest(bytes:&[u8])->String { blake3::hash(bytes).to_hex().to_string() }
pub fn fingerprint<T: serde::Serialize>(v:&T)->String {
    let bytes=serde_json::to_vec(v).expect("serializable state");
    digest(&bytes)
}
pub type Result<T> = std::result::Result<T,String>;
pub const ENGINE_API:u32=1;
pub const HZ:u32=60;
pub const MAX_SOLDIERS:usize=1024;
pub const MAX_GROUPS:usize=96;
pub const MAX_TICKS:u32=36_000;

#[cfg(any(test,feature="compiler"))]
pub mod fixtures;
#[cfg(any(feature="verification",test))]
pub mod verification;
