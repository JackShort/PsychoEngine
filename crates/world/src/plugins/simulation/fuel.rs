//! Project limits stay outside the immutable package and its permission grant.
//! Resolve exactly once when compiling the same plan on native and WebAssembly.
use super::*;

#[derive(Clone, Default, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct FuelBudget {
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub system_fuel: Map<Phase, u64>,
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub method_fuel: Map<String, u64>,
}

impl FuelBudget {
    pub fn is_empty(&self) -> bool {
        self.system_fuel.is_empty() && self.method_fuel.is_empty()
    }

    /// Convert a sparse project policy to the exact per-invocation ceilings.
    /// A package may tighten the module ceiling for individual entry points.
    pub fn resolve(plugin: &Plugin, policy: Option<&Self>) -> Result<Self> {
        let manifest = &plugin.manifest;
        if policy.is_some() && manifest.abi != ABI {
            return Err("project budgets require simulation-v2".into());
        }
        let mut active = Self::default();
        let fallback = manifest.limits.fuel;
        if let Some(spec) = &manifest.simulation {
            for &phase in &spec.systems {
                let limit = spec.system_fuel.get(&phase).copied().unwrap_or(fallback);
                active.system_fuel.insert(phase, limit);
            }
            for (method, desc) in &spec.methods {
                active
                    .method_fuel
                    .insert(method.clone(), desc.fuel.unwrap_or(fallback));
            }
        }
        if let Some(policy) = policy {
            lower(&mut active.system_fuel, &policy.system_fuel, "systemFuel")?;
            lower(&mut active.method_fuel, &policy.method_fuel, "methodFuel")?;
        }
        Ok(active)
    }
}

fn lower<K: Ord + std::fmt::Debug>(
    slots: &mut Map<K, u64>,
    caps: &Map<K, u64>,
    field: &str,
) -> Result<()> {
    for (key, &cap) in caps {
        let ceiling = slots
            .get_mut(key)
            .ok_or_else(|| format!("budget {field}.{key:?} has no declared entry"))?;
        if !(1..=*ceiling).contains(&cap) {
            return Err(format!(
                "budget {field}.{key:?} must fit 1..={ceiling}, received {cap}"
            ));
        }
        *ceiling = cap;
    }
    Ok(())
}

impl Play {
    pub fn set_plugin_budget(&mut self, id: &str, policy: FuelBudget) -> Result<()> {
        let plugin = self
            .plugins
            .get(id)
            .ok_or_else(|| format!("uninstalled plugin {id}"))?;
        FuelBudget::resolve(plugin, Some(&policy))?;
        if policy.is_empty() {
            self.plugin_budgets.remove(id);
        } else {
            self.plugin_budgets.insert(id.to_owned(), policy);
        }
        Ok(())
    }
}
