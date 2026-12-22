//! Authoring-side estimates use the same ceilings the runtime gives Wasmi.
use super::*;
use simulation::{FuelBudget, MAX_PHASE_FUEL};
use world::Play;

pub(super) fn apply(play: &mut Play, name: &str, budget: &Value) -> Result<()> {
    let policy: FuelBudget = serde_json::from_value(budget.clone())
        .with_context(|| format!("invalid project budget for {name}"))?;
    play.set_plugin_budget(name, policy)
        .map_err(anyhow::Error::msg)
}

pub(super) fn edit(p: &mut Project, a: &Value) -> Result<Value> {
    let name = id(a.text("id")?)?;
    let host = p.game.play.get_or_insert_with(Default::default);
    if let Some(expected) = a.opt("expected") {
        ensure!(
            host.plugins.get(name).is_some_and(|v| v.digest == expected),
            "plugin digest changed"
        )
    }
    let previous = host.plugin_budgets.get(name).cloned();
    apply(host, name, &a["budget"])?;
    Ok(
        json!({"id":name,"previous":previous,"budget":host.plugin_budgets.get(name),
        "reservations":summary(Some(host))?}),
    )
}

pub(crate) fn summary(host: Option<&Play>) -> Result<Value> {
    let mut bytes = 0usize;
    let mut fuel = 0u64;
    let mut declared = 0u64;
    let mut guests = serde_json::Map::new();
    if let Some(host) = host {
        for (id, plugin) in &host.plugins {
            bytes += plugin.wasm.len();
            if plugin.manifest.abi != simulation::ABI {
                continue;
            }
            let policy = host.plugin_budgets.get(id);
            let release = FuelBudget::resolve(plugin, None).map_err(anyhow::Error::msg)?;
            let active = FuelBudget::resolve(plugin, policy).map_err(anyhow::Error::msg)?;
            let reserved = active.system_fuel.values().copied().sum::<u64>();
            declared += release.system_fuel.values().sum::<u64>();
            fuel += reserved;
            guests.insert(
                id.clone(),
                json!({"project":policy,"declared":release,"effective":active,
                "systemFuelPerTick":reserved,"encodedBytes":plugin.wasm.len()}),
            );
        }
    }
    Ok(
        json!({"version":1,"guests":guests,"systemFuelPerTick":fuel,"declaredSystemFuelPerTick":declared,
        "systemLimit":MAX_PHASE_FUEL,"systemRemaining":MAX_PHASE_FUEL.saturating_sub(fuel),
        "encodedBytes":bytes,"encodedLimit":MAX_ENCODED,"encodedRemaining":MAX_ENCODED.saturating_sub(bytes)}),
    )
}
