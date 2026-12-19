//! One fresh Wasmi store per invocation. Only the guest's explicit state
//! region outlives a hook. All effects remain private until a zero exit code.
use super::program::{Procedure, Program};
use super::*;
use crate::sdk::extensions::Probe;
use contract::Op;
use wasmi::{Memory, TypedFunc};

#[derive(Clone, Copy)]
pub(crate) struct View<'a> {
    pub tick: u32,
    pub seed: u32,
    pub stage: &'a crate::Stage,
    /// The walk mesh with any runtime rebake applied, where a game is at hand.
    pub walk: Option<&'a crate::navigation::walk::Mesh>,
    pub physics: &'a crate::Physics,
    pub locks: Option<&'a crate::Locks>,
    pub poses: &'a Map<String, crate::arcade::Presentation>,
    pub previous: &'a Map<String, crate::arcade::Presentation>,
    pub pose_tick: u32,
    pub joint_layers: &'a crate::visual::joints::History,
    pub ensemble: &'a crate::visual::ensemble::Tracks,
    pub weather: &'a crate::climate::Weather,
    pub sounds: &'a crate::audio::Transport,
}
#[derive(Default)]
pub(super) struct Effects {
    pub state: Option<Bytes>,
    pub channels: Map<String, Published>,
    // Collision-checked integer keys avoid allocating strings on reads.
    // Only modified fields are staged. Untouched arrays stay in the original.
    pub writes: Map<(u32, u32, u32), (String, String, String, Value)>,
    pub read_buffer: Vec<u32>,
    pub actions: Vec<(String, crate::BodyAction)>,
    pub joints: Vec<bones::Write>,
    pub result: Value,
    pub cost: Cost,
    pub probe: Option<Box<Probe>>,
}
#[derive(Default, Debug, Serialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub struct Cost {
    pub fuel: u64,
    pub fuel_limit: u64,
    pub host_calls: u16,
    pub outputs: u16,
    pub transfer_bytes: u32,
    /// Zero words synthesized by set_prefix never cross the guest boundary.
    #[serde(skip_serializing_if = "no_fill")]
    pub zero_fill_bytes: u32,
    pub samples: u32,
    pub queries: u32,
    pub candidates: u32,
    pub iterated: u32,
    pub pose_nodes: u32,
    pub pose_work: u32,
    pub nav_rows: u32,
    pub nav_views: u32,
    pub nav_checks: u32,
    pub nav_candidate_bound: u32,
    pub controller_moves: u32,
    pub movement_rows: u32,
}
fn no_fill(bytes: &u32) -> bool {
    *bytes == 0
}
impl Effects {
    pub(super) fn commit(
        self,
        instance: &mut Instance,
        actions: &mut Vec<(String, crate::BodyAction)>,
    ) -> Value {
        if let Some(bytes) = self.state {
            instance.state = bytes;
        }
        instance.channels.extend(self.channels);
        for (id, component, name, value) in self.writes.into_values() {
            let record = instance.components.get_mut(&id).unwrap().get_mut(&component).unwrap();
            record[&name] = value;
        }
        actions.extend(self.actions);
        self.result
    }
}

pub(super) struct Call<'a> {
    pub view: View<'a>,
    pub previous_input: Option<&'a [u8]>,
    pub symbols: &'a schema::Symbols,
    pub program: &'a Program,
    pub instance: &'a Instance,
    pub token: u32,
    pub method: Option<&'a Procedure>,
    pub args: Value,
    pub effects: Effects,
    pub cache: crate::physics::FrameQueries,
    pub animation: bones::Cache,
    pub navigation: crate::navigation::walk::guest::Cache<'a>,
}
struct Guest<'a> {
    limits: StoreLimits,
    active: Option<Call<'a>>,
}
fn dispatch(mut c: Caller<'_, Guest<'_>>, op: Op, params: [u32; 5]) -> Vm<i32> {
    let mem = c
        .get_export("memory")
        .and_then(|x| x.into_memory())
        .ok_or_else(|| wasmi::Error::new("no guest memory"))?;
    let (data, guest) = mem.data_and_store_mut(&mut c);
    let call = guest
        .active
        .as_mut()
        .ok_or_else(|| wasmi::Error::new("imports are unavailable while binding state"))?;
    let start = call.effects.probe.as_ref().map(|p| (p.now)());
    let answer = call.dispatch(op, params, data);
    if let (Some(t), Some(p)) = (start, &mut call.effects.probe) {
        p.import(op, t)
    }
    answer.map_err(|e| wasmi::Error::new(format!("{op:?}: {e}")))
}

struct VmInstance<'a> {
    store: Store<Guest<'a>>,
    memory: Memory,
    step: TypedFunc<i32, i32>,
    state: Option<core::ops::Range<usize>>,
}
impl Program {
    fn bind<'a>(&self, fuel: u64) -> Result<VmInstance<'a>> {
        let module = self
            .module
            .as_ref()
            .ok_or("this extension has no guest code")?;
        let limits = StoreLimitsBuilder::new()
            .instances(1)
            .memories(1)
            .tables(1)
            .table_elements(512)
            .memory_size(65536 * usize::from(self.limits.memory_pages))
            .trap_on_grow_failure(true)
            .build();
        let mut store = Store::new(
            module.engine(),
            Guest {
                limits,
                active: None,
            },
        );
        store.limiter(|h| &mut h.limits);
        store.set_fuel(fuel).map_err(vm_error)?;
        // Only immutable code and import metadata are shared. Each function,
        // memory, table and mutable global belongs to this one fresh store.
        let imports = self
            .imports
            .iter()
            .map(|&op| {
                wasmi::Extern::Func(wasmi::Func::wrap(
                    &mut store,
                    move |c: Caller<'_, Guest<'_>>, a: u32, b: u32, d: u32, e: u32, f: u32| {
                        dispatch(c, op, [a, b, d, e, f])
                    },
                ))
            })
            .collect::<Vec<_>>();
        let code = wasmi::Instance::new(&mut store, module, &imports).map_err(vm_error)?;
        let memory = code
            .get_memory(&store, "memory")
            .ok_or("simulation guest must export memory")?;
        let step = code
            .get_typed_func::<i32, i32>(&store, "step")
            .map_err(vm_error)?;
        let state = if self.state_bytes == 0 {
            None
        } else {
            let ptr = code
                .get_typed_func::<(), i32>(&store, "state_ptr")
                .map_err(vm_error)?;
            let offset = ptr.call(&mut store, ()).map_err(vm_error)? as u32 as usize;
            let end = offset
                .checked_add(self.state_bytes as usize)
                .ok_or("invalid persistent state offset")?;
            if end > memory.data(&store).len() {
                return Err("state_ptr + stateBytes outside guest memory".into());
            }
            Some(offset..end)
        };
        Ok(VmInstance {
            store,
            memory,
            step,
            state,
        })
    }
    pub(super) fn check_exports(&self) -> Result<()> {
        self.bind(self.limits.fuel).map(|_| ())
    }

    pub(super) fn invoke(
        &self,
        view: View<'_>,
        symbols: &schema::Symbols,
        instance: &Instance,
        token: u32,
        method: Option<(&Procedure, &Value)>,
    ) -> Result<Effects> {
        self.invoke_with_input(view, symbols, instance, token, method, None)
    }

    pub(super) fn invoke_with_input(
        &self,
        view: View<'_>,
        symbols: &schema::Symbols,
        instance: &Instance,
        token: u32,
        method: Option<(&Procedure, &Value)>,
        previous_input: Option<&[u8]>,
    ) -> Result<Effects> {
        let args = if let Some((proc, args)) = method {
            proc.params.normalize(args, None, symbols)?
        } else {
            Value::Null
        };
        // Account from instantiation, including state_ptr, for both methods and hooks.
        let fuel = if let Some((proc, _)) = method {
            proc.fuel
        } else {
            let phase = match token {
                wire::PRE_PHYSICS => Phase::PrePhysics,
                wire::POST_PHYSICS => Phase::PostPhysics,
                wire::ANIMATION => Phase::Animation,
                _ => return Err("unknown hook token".into()),
            };
            *self.systems.get(&phase).ok_or("system hook not declared")?
        };
        let mut probe = Probe::start();
        let VmInstance {
            mut store,
            memory,
            step,
            state,
        } = self.bind(fuel)?;
        if let Some(p) = &mut probe {
            p.bound()
        }
        if let Some(range) = &state {
            let target = &mut memory.data_mut(&mut store)[range.clone()];
            if !instance.state.0.is_empty() {
                if instance.state.0.len() != target.len() {
                    return Err("persistent state size changed".into());
                }
                target.copy_from_slice(&instance.state.0);
            }
        }
        let mut effects = Effects {
            probe,
            ..Default::default()
        };
        if method.is_some() {
            effects.result = json!({})
        }
        let cache = crate::physics::FrameQueries::default();
        store.data_mut().active = Some(Call {
            view,
            previous_input,
            symbols,
            program: self,
            instance,
            token,
            method: method.map(|(m, _)| m),
            args,
            effects,
            cache,
            animation: Default::default(),
            navigation: Default::default(),
        });
        if let Some(p) = &mut store.data_mut().active.as_mut().unwrap().effects.probe {
            p.enter(instance.state.0.len())
        }
        let code = step.call(&mut store, token as i32).map_err(vm_error)?;
        if code != 0 {
            return Err(format!("guest step returned status {code}"));
        }
        let mut effects = store.data_mut().active.take().unwrap().effects;
        if let Some(p) = &mut effects.probe {
            p.leave()
        }
        if let Some((proc, _)) = method {
            if self
                .providers
                .surface
                .as_ref()
                .is_some_and(|q| wire::key(&q.method) == token)
                && ["height", "normal", "velocity", "foam", "wet"]
                    .iter()
                    .any(|&k| effects.result.get(k).is_none())
            {
                return Err(
                    "water.surface must write height, normal, velocity, foam and wet".into(),
                );
            }
            effects.result = proc.results.normalize(&effects.result, None, symbols)?;
        }
        if let Some(range) = state
            && !method.is_some_and(|(m, _)| m.mode == Mode::Query)
        {
            let bytes = &memory.data(&store)[range];
            if bytes != &instance.state.0[..] {
                effects.state = Some(Bytes(Arc::new(bytes.to_vec())));
            }
        }
        effects.cost.fuel_limit = fuel;
        effects.cost.fuel = fuel - store.get_fuel().map_err(vm_error)?;
        if let Some(p) = &mut effects.probe {
            p.finish(effects.state.as_ref().map_or(0, |v| v.0.len()))
        }
        Ok(effects)
    }
}
impl Call<'_> {
    pub(super) fn mutable(&mut self) -> Result<()> {
        if self.method.is_some_and(|m| m.mode == Mode::Query) {
            return Err("read-only query method cannot change simulation".into());
        }
        self.output()
    }
    pub(super) fn output(&mut self) -> Result<()> {
        let cost = &mut self.effects.cost;
        if cost.outputs >= self.program.limits.outputs {
            return Err("extension output budget exceeded".into());
        }
        cost.outputs += 1;
        Ok(())
    }
    pub(super) fn entity(&self, id: u32) -> Result<&str> {
        self.symbols
            .get(&id)
            .map(String::as_str)
            .ok_or_else(|| format!("unknown entity token {id:#x}"))
    }
}
