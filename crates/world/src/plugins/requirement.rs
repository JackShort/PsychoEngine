//! Explicit gameplay dependencies. Do not infer these by scanning scripts.
//! Conditional integrations remain optional, including providers with a
//! built-in fallback. Check even when the last package is being removed.
use super::*;

#[derive(Default, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Requirement {
    pub abi: Option<u32>,
    pub input: bool,
    pub methods: Map<String, simulation::Mode>,
    pub components: Set<String>,
    pub channels: Set<String>,
    pub passes: Set<String>,
}

pub(super) fn check(play: &Play) -> Result<()> {
    if play.extension_requirements.len() > MAX_PLUGINS {
        return Err("too many required extensions".into());
    }
    for (name, req) in &play.extension_requirements {
        let error = |s: &str| format!("extensionRequirements.{name}: {s}");
        let installed = play
            .plugins
            .get(name)
            .ok_or_else(|| error("required extension is missing"))?;
        let m = &installed.manifest;
        if req.abi.is_some_and(|abi| abi != m.abi) {
            return Err(error(&format!("incompatible ABI {}", m.abi)));
        }
        if req.input && !play.plugin_inputs.contains_key(name) {
            return Err(error("missing required compiled input"));
        }
        let guest = m.simulation.as_ref();
        for (id, mode) in &req.methods {
            if !guest
                .and_then(|g| g.methods.get(id))
                .is_some_and(|v| &v.mode == mode)
            {
                return Err(error(&format!(
                    "required {mode:?} method {id} is missing or changed mode"
                )));
            }
        }
        for id in &req.components {
            if !guest.is_some_and(|g| g.components.contains_key(id)) {
                return Err(error(&format!("missing required component {id}")));
            }
        }
        for id in &req.channels {
            if !guest.is_some_and(|g| g.channels.contains_key(id)) {
                return Err(error(&format!("missing required channel {id}")));
            }
        }
        for id in &req.passes {
            if !m
                .gpu
                .as_ref()
                .is_some_and(|g| g.passes.iter().any(|v| &v.id == id))
            {
                return Err(error(&format!("missing required GPU pass {id}")));
            }
        }
    }
    Ok(())
}
