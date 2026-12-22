//! Typed replacements for built-in algorithms. Each registered slot is
//! exclusive. The engine never selects an algorithm by plugin load order.
use super::*;
use std::cell::Cell;

pub const ATMOSPHERE: &str = "atmosphere.field";

#[derive(Default, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Providers {
    #[serde(rename = "atmosphere.field", skip_serializing_if = "Option::is_none")]
    pub atmosphere: Option<crate::climate::field::Provider>,
}

impl Providers {
    pub fn is_empty(&self) -> bool {
        self.atmosphere.is_none()
    }
    pub(super) fn resolved(spec: &Simulation) -> Result<Self> {
        let mut result = spec.providers.clone();
        if let Some(a) = &spec.atmosphere {
            if result.atmosphere.is_some() {
                return Err("atmosphere.field duplicates simulation.atmosphere".into());
            }
            result.atmosphere = Some(a.clone());
        }
        Ok(result)
    }
    pub(super) fn slots(&self) -> impl Iterator<Item = &'static str> {
        [(ATMOSPHERE, self.atmosphere.is_some())]
            .into_iter()
            .filter_map(|(id, active)| active.then_some(id))
    }
    fn report(&self, owner: &str, out: &mut Value) {
        let rows = json!(self);
        for slot in self.slots() {
            let mut row = rows[slot].clone();
            row["owner"] = json!(owner);
            out[slot] = row;
        }
    }
    pub(super) fn validate(
        &self,
        _plugin: &Plugin,
        _spec: &Simulation,
        _required: &mut Set<String>,
    ) -> Result<()> {
        Ok(())
    }
}
pub fn catalog() -> Value {
    json!({
        (ATMOSPHERE):{"version":1,"grant":crate::climate::field::GRANT,"kind":"channel","default":"builtin"}
    })
}
pub fn inspect(play: Option<&crate::Play>) -> Value {
    let mut out = json!({});
    if let Some(play) = play {
        for (id, plugin) in &play.plugins {
            if let Some(spec) = &plugin.manifest.simulation
                && let Ok(slots) = Providers::resolved(spec)
            {
                slots.report(id, &mut out);
            }
        }
    }
    out
}

#[derive(Default, Debug, Copy, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub queries: u32,
    pub fuel: u64,
    pub host_calls: u64,
    pub copy_bytes: u64,
}
#[derive(Default)]
pub struct Budget(Cell<Usage>);
impl Budget {
    pub fn usage(&self) -> Usage {
        self.0.get()
    }
}

impl crate::Arcade {
    pub(crate) fn step_bodies(
        &mut self,
        stage: &crate::Stage,
        tick: u32,
        locks: &crate::Locks,
    ) -> Result<()> {
        // Native compiled WaterField borrows `self.native_states` disjointly from
        // `&mut self.physics`: zero physics clone, zero Wasmi overhead.
        let native_water = stage.native_plugins.iter().find_map(|plugin| {
            let state = self.native_states.get_raw(plugin.id())?;
            plugin.water_field(state)
        });
        self.physics
            .step_locked(&stage.terrain, stage.water_y, tick, locks, native_water)
    }
}
impl crate::Run {
    pub fn providers(&self) -> Value {
        let mut result = json!({});
        if let Some(stage) = self.nav.stage.as_deref()
            && let Ok(plan) = stage.plugins.as_ref()
        {
            for (owner, program) in &plan.1.programs {
                program.providers.report(owner, &mut result);
            }
        }
        result
    }
}
