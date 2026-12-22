//! Portable simulation systems. The ABI uses fixed-width records, private
//! linear memory and integer keys. No interpreter state enters the recorder.
use super::*;
pub mod contract;
pub mod config;
pub mod controller;
pub mod bones;
#[cfg(any(feature = "compiler", test))]
pub mod exchange;
mod guest;
mod host;
mod reads;
mod memory;
mod phase;
pub(crate) mod script;
pub(crate) use phase::Budget;
mod program;
pub mod providers;
pub mod lights;
mod scene;
mod schema;
#[cfg(test)]
mod tests;
pub(crate) mod wire;
mod fuel;
pub use fuel::FuelBudget;
pub use guest::Cost;
pub(super) use program::Portfolio;
use serde_json::{Number, Value, json};
pub use wire::{FieldCell, FieldHeader, key};

pub const ABI: u32 = 2;
pub const PROFILE: &str = "simulation-v2";
pub const HOST: &str = "psy_v2";
pub const MAX_CODE: usize = 64 * 1024 * 1024;
pub const MAX_FUEL: u64 = 1_000_000_000;
pub const MAX_PAGES: u16 = 16_384;
pub const MAX_CALLS: u16 = u16::MAX;
pub const MAX_OUTPUTS: u16 = u16::MAX;
pub const MAX_STATE: u32 = 256 * 1024 * 1024;
pub const MAX_CHANNEL: u32 = 256 * 1024 * 1024;
pub const MAX_PERSISTENT: usize = 512 * 1024 * 1024;
pub const MAX_PHASE_FUEL: u64 = 4_000_000_000;
pub type Attachments = Map<String, Map<String, Value>>;

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Simulation {
    pub systems: Set<Phase>,
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub system_fuel: Map<Phase,u64>,
    pub state_bytes: u32,
    /// Optional command for changing a previously bound, compiled input.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_input_change: Option<String>,
    pub components: Map<String, Component>,
    pub methods: Map<String, Method>,
    pub channels: Map<String, Channel>,
    #[serde(skip_serializing_if="providers::Providers::is_empty")]
    pub providers: providers::Providers,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub atmosphere: Option<crate::climate::field::Provider>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lights: Option<lights::Stream>,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    PrePhysics,
    PostPhysics,
    Animation,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Channel {
    pub max_bytes: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Component {
    pub fields: Map<String, Field>,
}
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    #[default]
    Query,
    Command,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Method {
    pub mode: Mode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fuel: Option<u64>,
    pub params: Map<String, Field>,
    pub results: Map<String, Field>,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    F32,
    I32,
    U32,
    Bool,
    Vec2,
    Vec3,
    Vec4,
    Quat,
    Entity,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Field {
    #[serde(rename = "type")]
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u16>,
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
struct Bytes(Arc<Vec<u8>>);
impl Serialize for Bytes {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(&self.0[..]))
    }
}
impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let encoded = String::deserialize(d)?;
        if encoded.len() > (MAX_CHANNEL as usize).div_ceil(3) * 4 {
            return Err(serde::de::Error::custom("oversize extension buffer"));
        }
        let bytes = STANDARD.decode(encoded).map_err(serde::de::Error::custom)?;
        Ok(Self(Arc::new(bytes)))
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Published {
    tick: u32,
    data: Bytes,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Instance {
    state: Bytes,
    channels: Map<String, Published>,
    components: Map<String, Map<String, Value>>,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(transparent)]
pub struct Storage(Map<String, Instance>);
impl Storage {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn contains(&self, id: &str) -> bool {
        self.0.contains_key(id)
    }

    /// Component bindings belong to the stage. Only the target guest's
    /// private checkpoint and published channels depend on its cooked plan.
    pub(crate) fn change_input(&mut self, id: &str, migrate: bool) -> Result<()> {
        let instance = self.0.get_mut(id).ok_or_else(|| format!("inactive extension {id}"))?;
        if !migrate {
            instance.state = Bytes::default();
        }
        instance.channels.clear();
        Ok(())
    }
}
impl crate::Arcade {
    pub fn extension_channel(&self, plugin: &str, channel: &str) -> Option<&[u8]> {
        Some(&self.extensions.0.get(plugin)?.channels.get(channel)?.data.0[..])
    }
}
impl crate::Run {
    /// Last successful write. The renderer may observe the bytes many ticks later.
    pub fn extension_publication_tick(&self, plugin: &str, channel: &str) -> Option<u32> {
        Some(
            self.state.play.as_ref()?
                .extensions
                .0
                .get(plugin)?
                .channels
                .get(channel)?
                .tick,
        )
    }
    pub fn extension_channel(&self, plugin: &str, channel: &str) -> Option<&[u8]> {
        self.state.play.as_ref()?.extension_channel(plugin, channel)
    }
}

#[cfg(any(feature = "compiler", test))]
mod probe;

impl Plugin {
    pub fn validate_code(&self) -> Result<()> {
        if self.manifest.abi == ABI {
            program::Program::compile(self,None).map(|_| ())
        } else {
            Kernel::compile(self).map(|_| ())
        }
    }
}
impl Plan {
    pub(crate) fn final_pose_hooks(&self) -> bool {
        self.1.programs.values().any(|p|
            p.systems.contains_key(&Phase::Animation) ||
            (p.systems.contains_key(&Phase::PostPhysics) &&
             p.imports.iter().any(|op| matches!(op, contract::Op::Bone | contract::Op::JointRead))))
    }
    pub(crate) fn animation_hooks(&self) -> bool {
        self.1.programs.values().any(|p| p.systems.contains_key(&Phase::Animation))
    }
    pub(super) fn install_v2(&mut self, id: &str, plugin: &Plugin, policy:Option<&FuelBudget>) -> Result<()> {
        self.1.install(id, plugin, policy)
    }
    pub(super) fn bind_inputs(&mut self,play:&Play)->Result<()> {
        let mut total=0;
        let mut gpu=0;
        for (id,input) in &play.plugin_inputs {
            let plugin=play.plugins.get(id).ok_or_else(||format!("pluginInputs.{id} has no installed guest"))?;
            let bytes=input.checked(plugin).map_err(|e|format!("pluginInputs.{id}: {e}"))?;
            total+=bytes.len();
            gpu+=input.buffer_bytes();
            if gpu>config::MAX_BUFFERS_TOTAL{return Err("combined GPU products exceed 4 MiB".into())}
            if total>config::MAX_CONFIG_TOTAL{return Err("aggregate pluginInputs exceed 1 MiB".into())}
            let p=self.1.programs.get_mut(id).and_then(Arc::get_mut).ok_or("expected a new guest before binding")?;
            p.input=bytes;
        }
        Ok(())
    }
    pub fn from_project(p: &crate::Project) -> Result<Self> {
        let mut plan = p
            .game
            .play
            .as_ref()
            .map(Self::compile)
            .transpose()?
            .unwrap_or_default();
        plan.1.prepare(p)?;
        Ok(plan)
    }
    pub(crate) fn initialize(&self, p: &crate::Project) -> Result<Storage> {
        if self.1.programs.is_empty() {
            return Ok(Storage::default());
        }
        self.1.initial(p)
    }
}

pub(crate) fn bind(p: &crate::Project, base: String) -> String {
    if !p.game.play.as_ref().is_some_and(|play| {
        play.plugins
            .values()
            .any(|plugin| plugin.manifest.abi == ABI)
    }) {
        return base;
    }
    let base = bones::bind(p, base);
    let attached = p
        .scene
        .entities
        .iter()
        .filter(|e| !e.components.extensions.is_empty())
        .map(|e| (&e.id, &e.components.extensions, &e.components.transform))
        .collect::<Vec<_>>();
    crate::fingerprint(&(
        base,
        attached,
        crate::climate::Weather::from(&p.game.environment),
        &p.game.environment.atmosphere,
    ))
}
