//! Deterministic typed storage for active compiled `SimPlugin` states.
use super::{PluginId, PluginRegistry, PluginState};
use crate::Result;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Deserializer, Serialize, Serializer, ser::SerializeMap};
use std::any::Any;
use std::collections::BTreeMap;
use std::fmt;

/// Opaque fallback holder created when `PluginStates` is deserialized from JSON
/// (e.g. during checkpoint inspection or serde round-trips) without a live `InitCtx`.
/// Preserves exact canonical snapshot bytes, equality, cloning, and BLAKE3 digest.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SerializedPluginState(Vec<u8>);

impl PluginState for SerializedPluginState {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn clone_box(&self) -> Box<dyn PluginState> {
        Box::new(self.clone())
    }

    fn snapshot(&self) -> Vec<u8> {
        self.0.clone()
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        self.0.clear();
        self.0.extend_from_slice(bytes);
        Ok(())
    }
}

/// Ordered map of active compiled plugin runtime states stored inside `Arcade`.
/// Dormant plugins never insert an entry, so empty maps serialize nothing.
#[derive(Default)]
pub struct PluginStates(BTreeMap<String, Box<dyn PluginState>>);

impl PluginStates {
    pub fn new() -> Self {
        Self(BTreeMap::new())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn contains(&self, id: &str) -> bool {
        self.0.contains_key(id)
    }

    pub fn get_raw(&self, id: &str) -> Option<&dyn PluginState> {
        self.0.get(id).map(Box::as_ref)
    }

    pub fn get_raw_mut(&mut self, id: &str) -> Option<&mut dyn PluginState> {
        self.0.get_mut(id).map(Box::as_mut)
    }

    /// Where the pieces of an entity's broken model are, from the plugin that broke it.
    pub fn pieces(&self, entity: &str, alpha: f32) -> Option<crate::visual::Pieces> {
        self.0.values().find_map(|state| state.pieces(entity, alpha))
    }
    /// Whether `pieces` has any for it.
    pub fn broken(&self, entity: &str) -> bool {
        self.0.values().any(|state| state.broken(entity))
    }

    pub fn get<T: PluginState + 'static>(&self, id: &str) -> Option<&T> {
        self.0.get(id)?.as_any().downcast_ref::<T>()
    }

    pub fn get_mut<T: PluginState + 'static>(&mut self, id: &str) -> Option<&mut T> {
        self.0.get_mut(id)?.as_any_mut().downcast_mut::<T>()
    }

    pub fn insert(&mut self, id: String, state: Box<dyn PluginState>) -> Option<Box<dyn PluginState>> {
        self.0.insert(id, state)
    }

    pub fn remove(&mut self, id: &str) -> Option<Box<dyn PluginState>> {
        self.0.remove(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &dyn PluginState)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v.as_ref()))
    }

    pub fn snapshot_map(&self) -> BTreeMap<String, Vec<u8>> {
        self.0
            .iter()
            .map(|(id, state)| (id.clone(), state.snapshot()))
            .collect()
    }

    /// Atomically restore plugin states from canonical snapshot bytes.
    /// If any plugin ID is unknown/inactive or rejects its bytes, `self` is unchanged.
    pub fn restore_from_snapshots(&mut self, snapshots: &BTreeMap<String, Vec<u8>>) -> Result<()> {
        let mut staged = self.clone();
        for (id, bytes) in snapshots {
            let state = staged
                .0
                .get_mut(id)
                .ok_or_else(|| format!("unknown or inactive plugin state {id}"))?;
            state
                .restore(bytes)
                .map_err(|e| format!("plugin {id} restore failed: {e}"))?;
        }
        *self = staged;
        Ok(())
    }

    /// Move active plugin boxes into a `BTreeMap<PluginId, Box<dyn PluginState>>`
    /// keyed by `&'static str` IDs from `registry` with zero state cloning.
    pub(crate) fn take_for_registry(
        &mut self,
        registry: &PluginRegistry,
    ) -> (
        BTreeMap<PluginId, Box<dyn PluginState>>,
        BTreeMap<String, Box<dyn PluginState>>,
    ) {
        let mut active = BTreeMap::new();
        let mut extra = BTreeMap::new();
        for (id, state) in std::mem::take(&mut self.0) {
            if let Some(plugin) = registry.get(&id) {
                active.insert(plugin.id(), state);
            } else {
                extra.insert(id, state);
            }
        }
        (active, extra)
    }

    /// Move plugin boxes back after a tick phase or read-barrier completes.
    pub(crate) fn restore_from_registry(
        &mut self,
        active: BTreeMap<PluginId, Box<dyn PluginState>>,
        extra: BTreeMap<String, Box<dyn PluginState>>,
    ) {
        self.0 = extra;
        for (id, state) in active {
            self.0.insert(id.to_owned(), state);
        }
    }
}

impl Clone for PluginStates {
    fn clone(&self) -> Self {
        Self(
            self.0
                .iter()
                .map(|(k, v)| (k.clone(), v.clone_box()))
                .collect(),
        )
    }
}

impl PartialEq for PluginStates {
    fn eq(&self, other: &Self) -> bool {
        self.0.len() == other.0.len()
            && self
                .0
                .iter()
                .zip(other.0.iter())
                .all(|((k1, v1), (k2, v2))| k1 == k2 && v1.snapshot() == v2.snapshot())
    }
}

impl Eq for PluginStates {}

impl fmt::Debug for PluginStates {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut map = f.debug_map();
        for (id, state) in &self.0 {
            map.entry(id, &state.digest());
        }
        map.finish()
    }
}

impl Serialize for PluginStates {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (id, state) in &self.0 {
            let encoded = STANDARD.encode(state.snapshot());
            map.serialize_entry(id, &encoded)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for PluginStates {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let encoded = BTreeMap::<String, String>::deserialize(deserializer)?;
        let mut out = BTreeMap::new();
        for (id, b64) in encoded {
            let bytes = STANDARD.decode(&b64).map_err(|e| {
                serde::de::Error::custom(format!("invalid base64 snapshot for plugin {id}: {e}"))
            })?;
            out.insert(id, Box::new(SerializedPluginState(bytes)) as Box<dyn PluginState>);
        }
        Ok(Self(out))
    }
}
