use super::*;
use guest::{Cost, Effects, View};
use program::{Procedure, Program};

#[derive(Default)]
pub(crate) struct Budget {
    calls: u32,
    fuel: u64,
}
impl Budget {
    fn reserve(&mut self, method: &Procedure) -> Result<()> {
        self.calls += 1;
        self.fuel += method.fuel;
        if self.calls > 64 || self.fuel > MAX_PHASE_FUEL {
            return Err(format!("extension methods exceed 64 calls or {MAX_PHASE_FUEL} reserved fuel"));
        }
        Ok(())
    }
}

impl<'a> View<'a> {
    pub(crate) fn new(
        game: &'a crate::Arcade,
        stage: &'a crate::Stage,
        tick: u32,
        seed: u32,
    ) -> Self {
        Self {
            stage,
            walk: game.walk_mesh(stage),
            tick,
            seed,
            physics: &game.physics,
            locks: game.locks.as_ref(),
            poses: &game.poses,
            previous: &game.previous,
            pose_tick: tick,
            joint_layers: &game.joint_layers,
            ensemble: &game.ensemble,
            weather: game.weather(stage),
            sounds: &game.sounds,
        }
    }
    pub(super) fn portfolio(&self) -> Result<&'a Portfolio> {
        Ok(&self.stage.plugins.as_ref().map_err(Clone::clone)?.1)
    }
    fn method(&self, plugin: &str, name: &str) -> Result<(&'a Program, &'a Procedure)> {
        let p = self.portfolio()?.get(plugin)?;
        let method = p
            .methods
            .get(name)
            .ok_or_else(|| format!("unknown method {plugin}.{name}"))?;
        Ok((p, method))
    }
    pub(super) fn invoke(
        &self,
        storage: &Storage,
        budget: &mut Budget,
        plugin: &str,
        name: &str,
        args: &Value,
        query: bool,
    ) -> Result<Effects> {
        self.inspect_at(storage,budget,plugin,name,args,query,self.tick.saturating_sub(1))
    }
    fn inspect_at(
        &self, storage:&Storage,budget:&mut Budget,plugin:&str,name:&str,args:&Value,
        query:bool,pose_tick:u32,
    )->Result<Effects>{
        let (p, method) = self.method(plugin, name)?;
        if query && method.mode != Mode::Query {
            return Err(format!(
                "{plugin}.{name} is a command. Queue a request for this method"
            ));
        }
        budget.reserve(method)?;
        let instance = storage.instance(plugin)?;
        // Scripts observe the last pose before this tick's motion update.
        // Diagnostic snapshots read the committed pose of the stamped tick.
        let result=p.invoke(
            View {
                pose_tick,
                ..*self
            },
            &self.portfolio()?.symbols,
            instance,
            wire::key(name),
            Some((method, args)),
        )
        .map_err(|e| format!("{plugin}.{name}: {e}"))?;
        if let Some(probe)=&result.probe{probe.emit(plugin,&format!("method.{name}"),&result.cost)}
        Ok(result)
    }
}
impl Portfolio {
    pub(super) fn get(&self, id: &str) -> Result<&Program> {
        self.programs
            .get(id)
            .map(|p| p.as_ref())
            .ok_or_else(|| format!("missing simulation extension {id}"))
    }
}
impl Storage {
    fn instance(&self, id: &str) -> Result<&Instance> {
        self.0
            .get(id)
            .ok_or_else(|| format!("inactive simulation extension {id}"))
    }
    fn get_mut(&mut self, id: &str) -> Result<&mut Instance> {
        self.0
            .get_mut(id)
            .ok_or_else(|| format!("inactive simulation extension {id}"))
    }
    pub fn component(&self, id: &str, entity: &str, component: &str) -> Option<&Value> {
        self.0.get(id)?.components.get(entity)?.get(component)
    }
    pub fn records(&self, entity: &str) -> Map<&str, &Map<String, Value>> {
        self.0
            .iter()
            .filter_map(|(id, r)| r.components.get(entity).map(|v| (id.as_str(), v)))
            .collect()
    }
    pub fn describe(&self) -> Value {
        let rows=self.0.iter().map(|(id,s)|{
            let channels=s.channels.iter().map(|(name,p)|(name,json!({"used":p.data.0.len(),"revision":digest(&p.data.0),"tick":p.tick}))).collect::<Map<_,_>>();
            (id,json!({"stateBytes":s.state.0.len(),"stateDigest":digest(&s.state.0),"channels":channels,
               "entities":s.components.len(),"records":s.components.values().map(Map::len).sum::<usize>()}))
        }).collect::<Map<_,_>>();
        json!(rows)
    }
}

impl crate::Arcade {
    /// Invoke the declared migration against a private state copy. This is
    /// the sole boundary where the old and new inputs are available together.
    pub(crate) fn migrate_input(
        &mut self,
        previous: &crate::Stage,
        stage: &crate::Stage,
        tick: u32,
        seed: u32,
        id: &str,
        hook: &str,
    ) -> Result<Value> {
        let view = View::new(self, stage, tick, seed);
        let old = previous.plugins.as_ref().map_err(Clone::clone)?.1.get(id)?;
        let (program, method) = view.method(id, hook)?;
        if method.mode != Mode::Command {
            return Err("expected an input migration command".into());
        }
        let effects = program.invoke_with_input(
            view,
            &view.portfolio()?.symbols,
            self.extensions.instance(id)?,
            wire::key(hook),
            Some((method, &json!({}))),
            Some(&old.input),
        ).map_err(|why| format!("{id}.{hook}: {why}"))?;
        if !effects.actions.is_empty() || !effects.joints.is_empty() {
            return Err("input migration cannot submit physics or pose actions".into());
        }
        if effects.result.to_string().len() > 4096 {
            return Err("migration receipt exceeds 4096 bytes".into());
        }
        if effects.result["status"] != json!(1) {
            return Err(format!("{id}.{hook} rejected input: {}", effects.result));
        }
        Ok(effects.commit(self.extensions.get_mut(id)?, &mut Vec::new()))
    }
    pub(crate) fn run_method(
        &mut self,
        stage: &crate::Stage,
        tick: u32,
        seed: u32,
        budget: &mut Budget,
        plugin: &str,
        method: &str,
        args: &Value,
    ) -> Result<(Value, Cost)> {
        let view = View::new(self, stage, tick, seed);
        let effects = view.invoke(&self.extensions, budget, plugin, method, args, false)?;
        let cost = effects.cost;
        if !effects.actions.is_empty() {
            return Err("methods cannot submit physics actions".into());
        }
        let result = effects.commit(self.extensions.get_mut(plugin)?, &mut Vec::new());
        Ok((result, cost))
    }
    /// Every system in this phase observes the same incoming body state.
    /// Stable module and submission order determine the resulting force sum.
    pub(crate) fn systems(
        &mut self,
        stage: &crate::Stage,
        tick: u32,
        seed: u32,
        phase: Phase,
    ) -> Result<Vec<(String, Cost)>> {
        self.systems_owned(stage, tick, seed, phase, Default::default(), Default::default())
    }
    pub(crate) fn systems_owned(
        &mut self,
        stage: &crate::Stage,
        tick: u32,
        seed: u32,
        phase: Phase,
        mut changed_mass: std::collections::BTreeSet<String>,
        mut changed_motion: std::collections::BTreeSet<String>,
    ) -> Result<Vec<(String, Cost)>> {
        let mut reports = Vec::new();
        if self.extensions.is_empty() {
            return Ok(reports);
        }
        let plan = &stage.plugins.as_ref().map_err(Clone::clone)?.1;
        let mut actions = Vec::new();
        let mut writes = Vec::new();
        let mut moves = 0;
        let token = match phase {
            Phase::PrePhysics => wire::PRE_PHYSICS,
            Phase::PostPhysics => wire::POST_PHYSICS,
            Phase::Animation => wire::ANIMATION,
        };
        for (id, p) in &plan.programs {
            if !p.systems.contains_key(&phase) {
                continue;
            }
            let view = View::new(self, stage, tick, seed);
            let mut effects = p
                .invoke(
                    view,
                    &plan.symbols,
                    self.extensions.instance(id)?,
                    token,
                    None,
                )
                .map_err(|e| format!("extension {id}.{phase:?} at {tick}: {e}"))?;
            if let Some(probe)=&effects.probe{
                let label=match phase{Phase::PrePhysics=>"prePhysics",Phase::PostPhysics=>"postPhysics",Phase::Animation=>"animation"};
                probe.emit(id,label,&effects.cost);
            }
            reports.push((id.clone(), effects.cost));
            // All requests refer to the same immutable pre-physics view.
            // Resolve ownership before any controller reaches the solver.
            for (actor, action) in &effects.actions {
                if matches!(action, crate::BodyAction::MoveAndSlide(_)) {
                    moves += 1;
                    if moves > wire::CONTROLLER_MAX {
                        return Err("more than 256 controller moves in a stage".into());
                    }
                    if !changed_motion.insert(actor.clone()) {
                        return Err(format!("conflicting controller writes for {actor}"));
                    }
                }
            }
            for write in effects.joints.drain(..) {
                if writes.len() >= MAX_OUTPUTS as usize {
                    return Err("more than 4096 stage joint controls".into());
                }
                writes.push((id.as_str(), write));
            }
            effects.commit(self.extensions.get_mut(id)?, &mut actions);
            if actions.len() > 16384 {
                return Err("more than 16384 extension actions in a phase".into());
            }
        }
        if !writes.is_empty() {
            let view = View::new(self, stage, tick, seed);
            self.joint_layers.current = crate::sdk::extensions::shared("jointSolve",||
                bones::solve(view,self.locks.as_ref(),writes))?;
        }
        // Staged mass changes are unique across systems and the gameplay
        // transaction. Resolve them before this phase's impulses and forces.
        for (id, action) in &actions {
            if let crate::BodyAction::MassProperties(update) = action {
                if self.locks.as_ref().is_some_and(|l| l.actors.contains(id)) {
                    continue;
                }
                if !changed_mass.insert(id.clone()) {
                    return Err(format!("conflicting mass property writes for {id}"));
                }
                self.physics
                    .apply(id, crate::BodyAction::MassProperties(*update))
                    .map_err(|e| format!("extension {phase:?} on {id}: {e}"))?;
            }
        }
        for (id, action) in actions {
            if matches!(action, crate::BodyAction::MassProperties(_)) {
                continue;
            }
            if self.locks.as_ref().is_some_and(|l| l.actors.contains(&id)) {
                continue;
            }
            self.physics
                .apply(&id, action)
                .map_err(|e| format!("extension {phase:?} on {id}: {e}"))?;
        }
        Ok(reports)
    }
}

// A transition reuses the project's pinned plugin set. Carry only requested
// shared entities. Private buffers cross levels only by explicit plugin ID.
impl Storage {
    pub(crate) fn check_carry(&self, carry: &crate::levels::Carry) -> Result<()> {
        for id in &carry.extensions {
            self.instance(id)?;
        }
        Ok(())
    }
    pub(crate) fn inherit_extensions(
        &mut self,
        before: &Self,
        stage: &crate::Stage,
        carry: &crate::levels::Carry,
    ) -> Result<()> {
        if before.is_empty() && carry.extensions.is_empty() {
            return Ok(());
        }
        let plan = &stage.plugins.as_ref().map_err(Clone::clone)?.1;
        before.check_carry(carry)?;
        self.check_carry(carry)?;
        for (id, source) in &before.0 {
            let target = self.get_mut(id)?;
            let program = plan.get(id)?;
            if carry.extensions.contains(id) {
                target.state.clone_from(&source.state);
                target.channels.clone_from(&source.channels);
            }
            for entity in &carry.entities {
                if let Some(rows) = source.components.get(entity) {
                    for (name, value) in rows {
                        let record = target
                            .components
                            .get_mut(entity)
                            .and_then(|m| m.get_mut(name))
                            .ok_or_else(|| {
                                format!("missing carried component {entity}.{id}.{name}")
                            })?;
                        *record = program.components[name]
                            .normalize(value, None, &plan.symbols)
                            .map_err(|e| format!("carry {entity}.{id}.{name}.{e}"))?;
                    }
                }
            }
        }
        Ok(())
    }
}

impl Storage {
    pub fn atmosphere<'a>(
        &'a self,
        stage: &'a crate::Stage,
    ) -> Option<crate::climate::field::Binding<'a>> {
        if self.is_empty() {
            return None;
        }
        let plan = &stage.plugins.as_ref().ok()?.1;
        let (id, p) = plan
            .programs
            .iter()
            .find_map(|(id, program)| Some((id, program.providers.atmosphere.as_ref()?)))?;
        let packet = self.0.get(id)?.channels.get(&p.channel);
        Some(crate::climate::field::Binding {
            owner: id,
            channel: &p.channel,
            tick: packet.map(|p| p.tick),
            field: packet.and_then(|p| {
                crate::climate::field::Field::decode(&p.data.0)
                    .ok()
                    .flatten()
            }),
        })
    }
}
impl crate::Run {
    pub fn atmosphere_provider(&self) -> Option<crate::climate::field::Binding<'_>> {
        self.state.host()?
            .extensions
            .atmosphere(self.nav.stage.as_deref()?)
    }
}
/// Read a bounded set of declared query methods at a committed tick. This path
/// never installs guest state or runs gameplay. Each method sees the same data.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inspection {
    plugin: String,
    method: String,
    args: Value,
}
impl crate::Run {
    pub fn extension_queries(&self, rows:&Value)->Result<Value>{
        if !rows.as_array().is_some_and(|v|(1..=32).contains(&v.len())) || rows.to_string().len()>65536{
            return Err("extensionQueries requires 1..32 calls and at most 64 KiB".into())
        }
        let requests:Vec<Inspection>=serde_json::from_value(rows.clone()).map_err(|e|e.to_string())?;
        let stage=self.nav.stage.as_ref().ok_or("no active stage")?;
        let game=self.state.host().ok_or("no running extension host")?;
        let tick=self.state.tick;
        let view=View::new(game,stage,tick,self.state.seed);
        let mut budget=Budget::default();
        let mut replies=Vec::with_capacity(requests.len());
        let mut bytes=0usize;
        for row in requests{
            let result=view.inspect_at(&game.extensions,&mut budget,&row.plugin,&row.method,&row.args,true,tick)?;
            let reply=json!({"tick":tick,"plugin":row.plugin,"method":row.method,"args":row.args,
                "value":result.result,"cost":result.cost});
            bytes+=reply.to_string().len()+1;
            if bytes>256*1024{return Err("extension query results exceed 256 KiB, request a smaller batch".into())}
            replies.push(reply)
        }
        Ok(json!({"tick":tick,"rows":replies,"reservedFuel":budget.fuel}))
    }
}
