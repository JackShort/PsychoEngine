use super::*;
use contract::Op;
use schema::{Layout, Symbols};

pub(super) struct Procedure {
    pub mode: Mode,
    pub fuel: u64,
    pub params: Layout,
    pub results: Layout,
}
pub(super) struct ChannelBinding {
    pub id: String,
    pub max: u32,
    pub terrain: Vec<(String, crate::extension_gpu::terrain::TerrainWindow)>,
}
pub(super) struct Program {
    pub module: Option<Module>,
    pub input: Vec<u8>,
    // Matching validated imports in exact Wasm index order.
    pub imports: Vec<Op>,
    pub systems: Map<Phase, u64>,
    pub components: Map<String, Layout>,
    pub keys: Symbols,
    pub methods: Map<String, Procedure>,
    pub channels: Map<u32, ChannelBinding>,
    pub providers: providers::Providers,
    pub lights: Option<lights::Stream>,
    pub state_bytes: u32,
    pub limits: Limits,
}
impl Program {
    pub(super) fn compile(plugin: &Plugin, policy: Option<&FuelBudget>) -> Result<Self> {
        contract::validate(plugin)?;
        let effective = FuelBudget::resolve(plugin, policy)?;
        let m = &plugin.manifest;
        let empty = Simulation::default();
        let spec = m.simulation.as_ref().unwrap_or(&empty);
        let bytes = validation::scan(plugin, true)?;
        let keys = schema::symbols(spec.components.keys(), "component")?;
        schema::symbols(spec.methods.keys(), "method")?;
        schema::symbols(spec.channels.keys(), "channel")?;
        let mut components = Map::new();
        for (name, c) in &spec.components {
            let layout = Layout::new(&c.fields).map_err(|e| format!("components.{name}.{e}"))?;
            components.insert(name.clone(), layout);
        }
        let mut methods = Map::new();
        for (name, method) in &spec.methods {
            let params =
                Layout::new(&method.params).map_err(|e| format!("methods.{name}.params.{e}"))?;
            let results =
                Layout::new(&method.results).map_err(|e| format!("methods.{name}.results.{e}"))?;
            methods.insert(
                name.clone(),
                Procedure {
                    mode: method.mode,
                    fuel: effective.method_fuel[name],
                    params,
                    results,
                },
            );
        }
        let mut imports = Vec::new();
        let mut channels: Map<_, _> = spec.channels.iter().map(|(s, c)| {
            (wire::key(s), ChannelBinding { id: s.clone(), max: c.max_bytes, terrain: Vec::new() })
        }).collect();
        if let Some(graph) = &m.gpu {
            for (key, resource) in &graph.resources {
                if resource.moving_cells() == 0 { continue; }
                let window = resource.terrain_window()?;
                let channel = channels.get_mut(&wire::key(&window.source().id))
                    .filter(|binding| binding.id == window.source().id)
                    .ok_or("unknown terrain originChannel")?;
                channel.terrain.push((key.clone(), window));
            }
        }
        let module = if bytes.is_empty() {
            None
        } else {
            let mut config = Config::default();
            config
                .compilation_mode(wasmi::CompilationMode::Eager)
                .consume_fuel(true)
                .floats(true)
                .allow_start_fn(false)
                .ignore_custom_sections(true)
                .set_min_stack_height(4096)
                .set_max_stack_height(64 * 1024)
                .set_max_recursion_depth(128)
                .set_max_cached_stacks(1)
                .wasm_multi_memory(false)
                .wasm_tail_call(false)
                .enforced_limits(EnforcedLimits::strict());
            let engine = Engine::new(&config);
            let module = Module::new(&engine, &bytes).map_err(vm_error)?;
            // Resolve names once, at compilation. The function signature and
            // import kind are checked by Wasmi again on every instantiation.
            for item in module.imports() {
                let full = format!("{}.{}", item.module(), item.name());
                let op = contract::IMPORTS
                    .iter()
                    .find(|(id, _, _, _)| {
                        *id == full && item.module() == HOST && m.imports.contains(*id)
                    })
                    .map(|(_, _, _, op)| *op)
                    .ok_or_else(|| format!("cannot find definition for import {full}"))?;
                imports.push(op);
            }
            Some(module)
        };
        let program = Self {
            module,
            input:Vec::new(),
            imports,
            systems: effective.system_fuel,
            components,
            keys,
            methods,
            channels,
            providers: providers::Providers::resolved(spec)?,
            lights: spec.lights.clone(),
            state_bytes: spec.state_bytes,
            limits: m.limits.clone(),
        };
        if program.module.is_some() {
            program.check_exports()?
        }
        Ok(program)
    }
    pub(super) fn component(&self, k: u32) -> Result<(&str, &Layout)> {
        let name = self
            .keys
            .get(&k)
            .ok_or_else(|| format!("unknown component key {k:#x}"))?;
        Ok((name.as_str(), &self.components[name]))
    }
}

#[derive(Default, Clone)]
pub(in crate::plugins) struct Portfolio {
    pub(super) programs: Map<String, Arc<Program>>,
    pub symbols: Symbols,
    pub(super) animation: Option<Arc<bones::Catalog>>,
}
impl Portfolio {
    pub(in crate::plugins) fn is_empty(&self) -> bool {
        self.programs.is_empty()
    }
    pub(super) fn install(
        &mut self,
        id: &str,
        plugin: &Plugin,
        policy: Option<&FuelBudget>,
    ) -> Result<()> {
        let program = Program::compile(plugin, policy)?;
        for slot in program.providers.slots() {
            if let Some((other, _)) = self
                .programs
                .iter()
                .find(|(_, p)| p.providers.slots().any(|s| s == slot))
            {
                return Err(format!("{slot} provider conflict: {other} and {id}"));
            }
        }
        self.programs.insert(id.to_owned(), Arc::new(program));
        schema::symbols(self.programs.keys(), "extension")?;
        self.check_caps()
    }
    fn check_caps(&self) -> Result<()> {
        let mut memory = 0usize;
        let mut fuel = 0;
        for p in self.programs.values() {
            memory += p.state_bytes as usize;
            memory += p.channels.values().map(|c| c.max as usize).sum::<usize>();
            fuel += p.systems.values().sum::<u64>();
        }
        if memory > MAX_PERSISTENT {
            return Err("plugin channels and state exceed 4 MiB combined".into());
        }
        if fuel > MAX_PHASE_FUEL {
            return Err(format!("system hooks reserve more than {MAX_PHASE_FUEL} fuel per tick"));
        }
        Ok(())
    }
    pub(super) fn prepare(&mut self, p: &crate::Project) -> Result<Storage> {
        if self.programs.is_empty()
            && p.game
                .passive
                .as_ref()
                .is_none_or(|h| h.bindings.is_empty())
            && p.scene
                .entities
                .iter()
                .all(|e| e.components.extensions.is_empty())
        {
            return Ok(Storage::default());
        }
        self.symbols = schema::symbols(p.scene.entities.iter().map(|e| &e.id), "entity")?;
        if let Some(host) = &p.game.passive {
            let placements = crate::visual::ensemble::placements(p)?;
            let cast = schema::symbols(placements.iter().map(|e| &e.entity), "controller actor")?;
            for place in &placements {
                let k = wire::key(&place.entity);
                if let Some(old) = self.symbols.insert(k, place.entity.clone())
                    && (old != place.entity || place.source != place.entity)
                {
                    return Err(format!(
                        "ambiguous controller entity {} and {old}",
                        place.entity
                    ));
                }
            }
            for (id, rows) in &host.bindings {
                if cast.get(&wire::key(id)) != Some(id) || rows.is_empty() {
                    return Err(format!(
                        "game.passive.bindings.{id}: expected a controller actor and components"
                    ));
                }
            }
        }
        self.animation = bones::Catalog::prepare(p)?;
        if let Some(play) = &p.game.play {
            for s in play.cell_solids.physical_ids() {
                if self.symbols.insert(wire::key(s), s.clone()).is_some() {
                    return Err(format!("ambiguous cell body key for {s}"));
                }
            }
        }
        if self
            .symbols
            .insert(wire::GROUND, crate::physics::GROUND_ID.into())
            .is_some()
        {
            return Err("ambiguous terrain key".into());
        }
        self.initial(p)
    }
    pub(super) fn initial(&self, p: &crate::Project) -> Result<Storage> {
        let mut data = Storage(
            self.programs
                .keys()
                .map(|id| (id.clone(), Instance::default()))
                .collect(),
        );
        let mut bytes = 0usize;
        let mut rows = 0usize;
        let roots = p
            .scene
            .entities
            .iter()
            .map(|e| (&e.id, &e.components.extensions, e.parent.is_some()));
        let bound = p
            .game
            .passive
            .iter()
            .flat_map(|h| h.bindings.iter().map(|(id, rows)| (id, rows, false)));
        for (entity, extensions, nested) in roots.chain(bound) {
            for (plugin, records) in extensions {
                let at = format!("{entity}.Extensions.{plugin}");
                if nested {
                    return Err(format!("{at}: attach simulation components to scene roots"));
                }
                let program = self
                    .programs
                    .get(plugin)
                    .ok_or_else(|| format!("{at}: missing simulation plugin"))?;
                if records.is_empty() {
                    return Err(format!("{at}: expected at least one component"));
                }
                let mut normalized = Map::new();
                for (name, v) in records {
                    let layout = program
                        .components
                        .get(name)
                        .ok_or_else(|| format!("{at}: unknown component {name}"))?;
                    rows += 1;
                    bytes += layout.words * 4;
                    if rows > schema::MAX_ROWS || bytes > schema::MAX_COMPONENT_BYTES {
                        return Err(format!(
                            "{at}: extension data exceeds 4096 records or 2 MiB of field words"
                        ));
                    }
                    let record = layout
                        .normalize(v, None, &self.symbols)
                        .map_err(|msg| format!("{at}.{name}.{msg}"))?;
                    normalized.insert(name.clone(), record);
                }
                if data
                    .0
                    .get_mut(plugin)
                    .unwrap()
                    .components
                    .insert(entity.clone(), normalized)
                    .is_some()
                {
                    return Err(format!("{at}: duplicate entity attachment"));
                }
            }
        }
        Ok(data)
    }
}
