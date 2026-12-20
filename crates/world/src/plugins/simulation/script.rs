//! Immediate PS reads borrow one staged snapshot, including the guest's
//! persistent state. Method calls and deferred effects share a fuel ledger.
use super::*;
use guest::View;

/// Owned only while the VM runs. Moving these maps through the scene guard
/// avoids cloning the entire world for every behavior or guest query.
pub(crate) struct Barrier {
    poses: Map<String, crate::arcade::Presentation>,
    previous: Map<String, crate::arcade::Presentation>,
    joint_layers: crate::visual::joints::History,
    ensemble: crate::visual::ensemble::Tracks,
    weather: crate::climate::Weather,
    sounds: crate::audio::Transport,
    storage: Storage,
    seed: u32,
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum Access {
    Extension { plugin: String, request: Read },
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
enum Read {
    Read { entity: String, component: String },
    Members { component: String },
    Query { method: String, args: Value },
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Request {
    Extension {
        plugin: String,
        method: String,
        args: Value,
    },
}

impl Barrier {
    pub(crate) fn take(game: &mut crate::Arcade, stage: &crate::Stage, seed: u32) -> Option<Self> {
        if game.extensions.is_empty() {
            return None;
        }
        let weather = game.weather(stage).clone();
        Some(Self {
            weather,
            sounds: std::mem::take(&mut game.sounds),
            seed,
            poses: std::mem::take(&mut game.poses),
            previous: std::mem::take(&mut game.previous),
            joint_layers: std::mem::take(&mut game.joint_layers),
            ensemble: std::mem::take(&mut game.ensemble),
            storage: std::mem::take(&mut game.extensions),
        })
    }
    pub(crate) fn previous(&self) -> &Map<String, crate::arcade::Presentation> {
        &self.previous
    }
    pub(crate) fn restore(self, game: &mut crate::Arcade) {
        game.extensions = self.storage;
        game.sounds = self.sounds;
        game.poses = self.poses;
        game.previous = self.previous;
        game.joint_layers = self.joint_layers;
        game.ensemble = self.ensemble;
    }
    pub(crate) fn atmosphere<'a>(
        &'a self,
        stage: &'a crate::Stage,
    ) -> Option<crate::climate::field::Binding<'a>> {
        self.storage.atmosphere(stage)
    }
    pub(crate) fn water<'a>(
        &'a self,
        stage: &'a crate::Stage,
        physics: &'a crate::Physics,
        tick: u32,
        budget: &'a providers::Budget,
    ) -> Option<providers::Water<'a>> {
        providers::Water::bind(
            View {
                stage,
                walk: None,
                physics,
                tick,
                locks: None,
                seed: self.seed,
                poses: &self.poses, previous:&self.previous, pose_tick:tick, joint_layers:&self.joint_layers, ensemble:&self.ensemble,
                weather: &self.weather,
                sounds: &self.sounds,
            },
            &self.storage,
            budget,
        )
    }
    pub(crate) fn read(
        &self,
        packet: &Value,
        allowed: Option<&Set<String>>,
        budget: &mut Budget,
        stage: &crate::Stage,
        physics: &crate::Physics,
        tick: u32,
    ) -> Result<(Value, Cost)> {
        let Access::Extension { plugin, request } =
            crate::parse_json_value(packet).map_err(|e| e.to_string())?;
        if allowed.is_some_and(|names| !names.contains(&plugin)) {
            return Err(format!("undeclared plugin {plugin}"));
        }
        let view = View {
            stage,
            walk: None,
            physics,
            tick,
            locks: None,
            poses: &self.poses, previous:&self.previous, pose_tick:tick, joint_layers:&self.joint_layers, ensemble:&self.ensemble,
            weather: &self.weather,
            sounds: &self.sounds,
            seed: self.seed,
        };
        let program = view.portfolio()?.get(&plugin)?;
        let check = |name: &str| -> Result<()> {
            if program.components.contains_key(name) {
                Ok(())
            } else {
                Err(format!("unknown component {plugin}.{name}"))
            }
        };
        let value = match request {
            Read::Read { entity, component } => {
                check(&component)?;
                self.storage
                    .component(&plugin, &entity, &component)
                    .cloned()
                    .unwrap_or(Value::Null)
            }
            Read::Members { component } => {
                check(&component)?;
                let rows = &self
                    .storage
                    .0
                    .get(&plugin)
                    .ok_or("inactive extension")?
                    .components;
                json!(
                    rows.iter()
                        .filter(|(_, r)| r.contains_key(&component))
                        .map(|(id, _)| id)
                        .collect::<Vec<_>>()
                )
            }
            Read::Query { method, args } => {
                let reply = view.invoke(&self.storage, budget, &plugin, &method, &args, true)?;
                return Ok((reply.result, reply.cost));
            }
        };
        Ok((value, Cost::default()))
    }
}

impl Storage {
    pub(crate) fn patch(
        &mut self,
        stage: &crate::Stage,
        plugin: &str,
        entity: &str,
        component: &str,
        patch: &Value,
    ) -> Result<()> {
        let plan = &stage.plugins.as_ref().map_err(Clone::clone)?.1;
        let program = plan.get(plugin)?;
        let layout = program
            .components
            .get(component)
            .ok_or_else(|| format!("unknown component {plugin}.{component}"))?;
        let previous = self
            .0
            .get_mut(plugin)
            .and_then(|r| r.components.get_mut(entity))
            .and_then(|r| r.get_mut(component))
            .ok_or_else(|| format!("{entity}: missing {plugin}.{component}"))?;
        *previous = layout
            .normalize(patch, Some(previous), &plan.symbols)
            .map_err(|e| format!("{entity}.Extensions.{plugin}.{component}.{e}"))?;
        Ok(())
    }
}

/// Include named PS functions only when a project opts into simulation
/// components or methods. Other projects retain byte-identical linked PS.
#[cfg(any(feature = "compiler", test))]
pub(crate) fn link(text: &mut String, play: &crate::Play) -> Result<()> {
    let mut plugins = Map::new();
    for (id, p) in &play.plugins {
        if let Some(spec) = &p.manifest.simulation
            && (!spec.methods.is_empty() || !spec.components.is_empty())
        {
            plugins.insert(
                id,
                spec.methods
                    .iter()
                    .map(|(k, v)| (k, v.mode))
                    .collect::<Map<_, _>>(),
            );
        }
    }
    if plugins.is_empty() {
        return Ok(());
    }
    let at = text
        .find("    return {ctx,report:")
        .ok_or("missing SDK context constructor")?;
    let names = serde_json::to_string(&plugins).map_err(|e| e.to_string())?;
    let mut api=include_str!("extension.psy").replace("__EXTENSION_METHODS__", &names);
    if play.sdk.as_ref().and_then(|s|s.actor_view.as_ref()).is_some_and(crate::sdk::ActorView::filters_actors) {
        api=format!("{}{}",include_str!("extension-targets.psy"),api.replace("handle(target)","extensionTarget(target)"));
    }
    text.insert_str(at,&api);
    Ok(())
}
