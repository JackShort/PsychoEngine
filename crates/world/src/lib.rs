//! Authoritative, platform-independent game data. No platform clock or renderer lives here.
#[cfg(not(target_arch = "wasm32"))]
pub mod broken_off;
#[cfg(not(target_arch = "wasm32"))]
pub mod hidden;
pub mod parallel;
pub mod typed_json;
pub mod controls;
pub mod elements;
pub mod schema;
pub mod places;
pub mod budgets;
pub mod state_size;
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
pub mod shader_text;
pub mod materials;
#[cfg(feature = "shader-ir")]
pub mod override_emission;
pub use materials::{MaterialAsset,MaterialFunction,MaterialInstance};
pub mod visual;
pub use visual::Visual;
pub mod sdk;
pub mod npc;
pub mod plugin;
pub mod levels;
pub mod params;
pub use params::{ParamSource,ParamSpec,ParamType,ParamValue,RuntimeParams,TriggerSpec};
pub mod caption;
pub mod cutscene;
pub mod sequence;
pub mod arcade;
pub mod shared;
pub mod network_view;
mod progress;
pub mod rearranged;
mod project_text;
pub mod debug_draw;
pub mod climate;
pub mod graphics;
#[cfg(feature = "compiler")]
mod lost_stores;
pub mod particles;
pub mod gas;
pub mod illumination;
pub mod light_profile;
pub mod reflections;
pub mod grading;
pub use arcade::*;
pub use shared::{Blocks, Lent, Patched, Shared};
pub use progress::*;
pub mod terrain;
pub mod terrain_surface;
pub mod ground;
pub mod audio;
pub use terrain::{Terrain,Landform,Water};
pub mod navigation;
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
/// Whether a value takes more bytes as JSON than `limit`. It is only written out if it might.
pub(crate) fn json_longer(v:&serde_json::Value,limit:usize)->bool{
    use serde_json::Value;
    fn most(v:&Value)->usize{
        match v{
            Value::Null|Value::Bool(_)=>5,
            Value::Number(_)=>32,
            Value::String(s)=>s.len()*6+2,
            Value::Array(list)=>2+list.iter().map(|v|most(v)+1).sum::<usize>(),
            Value::Object(map)=>2+map.iter().map(|(k,v)|k.len()*6+4+most(v)).sum::<usize>(),
        }
    }
    most(v)>limit&&json_byte_len(v)>limit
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
/// Default match length and inline work batch unit.
pub const MAX_TICKS:u32=36_000;
/// Maximum session horizon (~1.13 years at 60 Hz; backed by a 64-bit 48 kHz audio sample clock).
pub const MAX_PLAY_TICKS:u32=u32::MAX / 2;

#[cfg(any(test,feature="compiler"))]
pub mod fixtures;
