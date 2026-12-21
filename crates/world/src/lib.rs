//! Authoritative, platform-independent game data. No platform clock or renderer lives here.
pub mod schema;
pub mod budgets;
pub use budgets::{
    AssetBudgets, BudgetTarget, BudgetTelemetry, Budgets, GeometryBudgets, ParticleBudgets,
    RenderTier, RenderingBudgets, ResolvedAssetBudgets, ResolvedBudgets, ResolvedGeometryBudgets,
    ResolvedParticleBudgets, ResolvedRenderingBudgets, ResolvedSimulationBudgets,
    ResolvedWorldBudgets, SimulationBudgets, WorldBudgets,
};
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
pub mod network_view;
pub mod debug_draw;
pub mod climate;
pub mod graphics;
pub mod extension_gpu;
pub mod particles;
pub mod illumination;
pub mod light_profile;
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
/// Exact compact JSON byte length without allocating an intermediate String or Vec.
pub(crate) fn json_byte_len(v:&serde_json::Value)->usize{
    struct Counter(usize);
    impl std::io::Write for Counter{
        fn write(&mut self,buf:&[u8])->std::io::Result<usize>{self.0+=buf.len();Ok(buf.len())}
        fn flush(&mut self)->std::io::Result<()>{Ok(())}
    }
    let mut c=Counter(0);
    let _=serde_json::to_writer(&mut c,v);
    c.0
}
pub fn fingerprint<T: serde::Serialize>(v:&T)->String {
    let bytes=serde_json::to_vec(v).expect("serializable state");
    digest(&bytes)
}
/// On wasm32, route JSON deserialization through `serde_json::Value` so all
/// workspace types share one `Deserialize` monomorphization instead of separate
/// `StrRead`, `SliceRead`, and `&Value` copies.
pub fn parse_json<T: serde::de::DeserializeOwned>(text:&str)->serde_json::Result<T> {
    #[cfg(target_arch = "wasm32")]
    {
        let value: serde_json::Value = serde_json::from_str(text)?;
        serde_json::from_value(value)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        serde_json::from_str(text)
    }
}
pub fn parse_json_slice<T: serde::de::DeserializeOwned>(bytes:&[u8])->Result<T> {
    #[cfg(target_arch = "wasm32")]
    {
        let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
        parse_json(text).map_err(|e| e.to_string())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        serde_json::from_slice(bytes).map_err(|e| e.to_string())
    }
}
pub fn parse_json_value<T: serde::de::DeserializeOwned>(value:&serde_json::Value)->serde_json::Result<T> {
    #[cfg(target_arch = "wasm32")]
    {
        serde_json::from_value(value.clone())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        T::deserialize(value)
    }
}
pub type Result<T> = std::result::Result<T,String>;
pub const ENGINE_API:u32=1;
pub const HZ:u32=60;
pub const MAX_SOLDIERS:usize=1024;
pub const MAX_GROUPS:usize=96;
/// Default match length and work bound for a single offline step request.
pub const MAX_TICKS:u32=36_000;
/// Explicit scripted sessions may span the representable 48 kHz sample clock.
/// Keep this separate from batch, timer, and legacy battle budgets.
pub const MAX_PLAY_TICKS:u32=u32::MAX / audio::TICK;

#[cfg(any(test,feature="compiler"))]
pub mod fixtures;
#[cfg(any(feature="verification",test))]
pub mod verification;
