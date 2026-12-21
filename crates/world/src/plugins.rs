//! Portable WebAssembly extensions. Modules execute in a fresh, fuel-bounded
//! interpreter store for each request. Only typed integer inputs, deterministic
//! facts and bounded results may cross the ABI. The caller owns durable state.
use crate::{Play, Result, digest, valid_id};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap as Map, BTreeSet as Set},
    sync::Arc,
};
use wasmi::{
    Caller, Config, EnforcedLimits, Engine, Linker, Module, Store, StoreLimits, StoreLimitsBuilder,
};

#[cfg(test)]
mod tests;
mod validation;
mod requirement;
pub use requirement::Requirement;
#[cfg(feature="compiler")] pub mod cook;
pub mod simulation;
pub use simulation::Simulation;

pub const ABI: u32 = 1;
pub const PROFILE: &str = "integer-v1";
pub const HOST: &str = "psy_v1";
pub const MAX_MODULE_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_PLUGINS: usize = 1024;
/// Aggregate base64, including padding.
pub const MAX_ENCODED: usize = 256 * 1024 * 1024;
pub const MAX_CALLS: usize = 1024;
pub const MAX_ARGS: usize = 65_536;
pub const MAX_FUEL: u64 = 1_000_000_000;
pub const MAX_PAGES: u16 = 16_384;
pub const MAX_HOST_CALLS: u16 = u16::MAX;
pub const MAX_OUTPUTS: u16 = u16::MAX;
pub const MAX_FUEL_PER_BATCH: u64 = 4_000_000_000;
/// Full import name, required capability and Wasm signature.
pub const IMPORTS: [(&str, &str, &str); 4] = [
    ("psy_v1.arg", "request.read", "(i32) -> i32"),
    ("psy_v1.emit", "result.write", "(i32) -> ()"),
    ("psy_v1.tick", "time.tick", "() -> i32"),
    ("psy_v1.seed", "world.seed", "() -> i32"),
];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Limits {
    pub fuel: u64,
    pub memory_pages: u16,
    pub host_calls: u16,
    pub outputs: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    pub version: String,
    pub abi: u32,
    pub profile: String,
    pub targets: Set<String>,
    pub imports: Set<String>,
    pub capabilities: Set<String>,
    pub limits: Limits,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub simulation: Option<Simulation>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub gpu: Option<crate::extension_gpu::Graph>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub dsp: Option<serde_json::Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Plugin {
    pub manifest: Manifest,
    /// Project-side grants, independent of what the module requests.
    pub grants: Set<String>,
    pub digest: String,
    pub wasm: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub plugin: String,
    #[serde(default)]
    pub args: Vec<i32>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Reply {
    pub plugin: String,
    pub value: i32,
    pub output: Vec<i32>,
}
/// Cost counters stay outside gameplay. Only the result enters the next frame.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub result: Reply,
    pub fuel: u64,
    pub host_calls: u16,
}

#[cfg(any(feature = "compiler", test))]
impl Plugin {
    /// Accept source text only through the authoring/compiler boundary.
    pub fn from_wat(manifest: Manifest, grants: Set<String>, text: &str) -> Result<Self> {
        if text.len() > 256 * 1024 {
            return Err("WAT source exceeds 256 KiB".into());
        }
        let bytes = wat::parse_str(text).map_err(|e| format!("invalid WAT: {e}"))?;
        Self::from_bytes(manifest, grants, &bytes)
    }
    pub fn from_bytes(manifest: Manifest, grants: Set<String>, bytes: &[u8]) -> Result<Self> {
        let cap=if manifest.abi == simulation::ABI { simulation::MAX_CODE } else { MAX_MODULE_BYTES };
        if bytes.len() > cap {
            return Err(format!("plugin binary exceeds {} KiB",cap/1024));
        }
        let plugin = Self {
            manifest,
            grants,
            digest: digest(bytes),
            wasm: STANDARD.encode(bytes),
        };
        plugin.validate_code()?;
        Ok(plugin)
    }
}
impl Plugin {
    pub fn call(&self, id: &str, tick: u32, seed: u32, args: &[i32]) -> Result<Report> {
        Kernel::compile(self)?.call(id, tick, seed, args)
    }
}

struct Host {
    limits: StoreLimits,
    policy: Limits,
    tick: u32,
    seed: u32,
    args: Vec<i32>,
    output: Vec<i32>,
    calls: u16,
}
type Vm<T> = std::result::Result<T, wasmi::Error>;
impl Host {
    fn charge(&mut self) -> Vm<()> {
        if self.calls >= self.policy.host_calls {
            return Err(wasmi::Error::new("host call budget exceeded"));
        }
        self.calls += 1;
        Ok(())
    }
}
struct Kernel {
    module: Module,
    linker: Linker<Host>,
    limits: Limits,
}
fn vm_error(e: wasmi::Error) -> String {
    format!("WebAssembly: {e}")
}

impl Kernel {
    fn compile(plugin: &Plugin) -> Result<Self> {
        let bytes = validation::module(plugin)?;
        let mut config = Config::default();
        config
            // Lazy translation charges whichever invocation first reaches a
            // guest function. Eager compilation keeps cold and warm replays equal.
            .compilation_mode(wasmi::CompilationMode::Eager)
            .consume_fuel(true)
            .floats(false)
            .allow_start_fn(false)
            .ignore_custom_sections(true)
            .set_min_stack_height(4096)
            .set_max_stack_height(64 * 1024)
            .set_max_recursion_depth(128)
            .set_max_cached_stacks(1)
            .wasm_reference_types(false)
            .wasm_multi_memory(false)
            .wasm_tail_call(false)
            .wasm_saturating_float_to_int(false)
            .wasm_extended_const(false)
            .enforced_limits(EnforcedLimits::strict());
        let engine = Engine::new(&config);
        let module = Module::new(&engine, &bytes).map_err(vm_error)?;
        let mut linker = Linker::new(&engine);
        // Link exactly the already authorized imports. No WASI or ambient host.
        for import in &plugin.manifest.imports {
            match import.as_str() {
                "psy_v1.arg" => {
                    linker.func_wrap(HOST, "arg", |mut c: Caller<'_, Host>, i: i32| -> Vm<i32> {
                        let h = c.data_mut();
                        h.charge()?;
                        h.args
                            .get(i as usize)
                            .copied()
                            .ok_or_else(|| wasmi::Error::new("argument index out of bounds"))
                    })
                }
                "psy_v1.emit" => {
                    linker.func_wrap(HOST, "emit", |mut c: Caller<'_, Host>, v: i32| -> Vm<()> {
                        let h = c.data_mut();
                        h.charge()?;
                        if h.output.len() >= h.policy.outputs as usize {
                            return Err(wasmi::Error::new("output budget exceeded"));
                        }
                        h.output.push(v);
                        Ok(())
                    })
                }
                "psy_v1.tick" => {
                    linker.func_wrap(HOST, "tick", |mut c: Caller<'_, Host>| -> Vm<i32> {
                        let h = c.data_mut();
                        h.charge()?;
                        Ok(h.tick as i32)
                    })
                }
                "psy_v1.seed" => {
                    linker.func_wrap(HOST, "seed", |mut c: Caller<'_, Host>| -> Vm<i32> {
                        let h = c.data_mut();
                        h.charge()?;
                        Ok(h.seed as i32)
                    })
                }
                _ => return Err(format!("unknown import {import}")),
            }
            .map_err(|e| format!("linker: {e}"))?;
        }
        let kernel = Self {
            module,
            linker,
            limits: plugin.manifest.limits.clone(),
        };
        // Check signatures and data segment placement before accepting the project.
        kernel.instantiate(0, 0, &[]).map_err(vm_error)?;
        Ok(kernel)
    }
    fn instantiate(
        &self,
        tick: u32,
        seed: u32,
        args: &[i32],
    ) -> Vm<(Store<Host>, wasmi::TypedFunc<i32, i32>)> {
        let limits = StoreLimitsBuilder::new()
            .instances(1)
            .memories(1)
            .tables(0)
            .table_elements(0)
            .memory_size(65536 * self.limits.memory_pages as usize)
            .trap_on_grow_failure(true)
            .build();
        let mut store = Store::new(
            self.module.engine(),
            Host {
                limits,
                policy: self.limits.clone(),
                tick,
                seed,
                args: args.to_vec(),
                output: Vec::new(),
                calls: 0,
            },
        );
        store.limiter(|h| &mut h.limits);
        store.set_fuel(self.limits.fuel)?;
        let instance = self
            .linker
            .instantiate_and_start(&mut store, &self.module)?;
        let run = instance.get_typed_func::<i32, i32>(&store, "run")?;
        Ok((store, run))
    }
    fn call(&self, id: &str, tick: u32, seed: u32, args: &[i32]) -> Result<Report> {
        if args.len() > MAX_ARGS {
            return Err("plugin request exceeds 256 i32 words".into());
        }
        let (mut store, run) = self.instantiate(tick, seed, args).map_err(vm_error)?;
        let value = run.call(&mut store, args.len() as i32).map_err(vm_error)?;
        let fuel = self.limits.fuel - store.get_fuel().map_err(vm_error)?;
        let host = store.into_data();
        Ok(Report {
            fuel,
            host_calls: host.calls,
            result: Reply {
                plugin: id.into(),
                value,
                output: host.output,
            },
        })
    }
}

#[derive(Clone, Default)]
pub struct Plan(Map<String, Arc<Kernel>>,simulation::Portfolio);
impl std::fmt::Debug for Plan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}
impl Plan {
    pub fn compile(play: &Play) -> Result<Self> {
        requirement::check(play)?;
        if play.plugins.len() > MAX_PLUGINS
            || play.plugins.values().map(|p| p.wasm.len()).sum::<usize>() > MAX_ENCODED
        {
            return Err(format!("at most {MAX_PLUGINS} plugins with {MAX_ENCODED} bytes of base64 code in total"));
        }
        if play.plugin_inputs.values().map(|s|s.data.len()).sum::<usize>()>simulation::config::MAX_CONFIG_TOTAL.div_ceil(3)*4+4*MAX_PLUGINS {
            return Err("aggregate pluginInputs exceed 1 MiB".into())
        }
        for (id,policy) in &play.plugin_budgets {
            if policy.is_empty() || !play.plugins.get(id).is_some_and(|p| p.manifest.abi == simulation::ABI) {
                return Err(format!("pluginBudgets.{id} needs an installed simulation-v2 guest and at least one limit"))
            }
        }
        crate::extension_gpu::check_totals(play.plugins.values().filter_map(|p|p.manifest.gpu.as_ref()))?;
        crate::extension_gpu::order::resolve(play)?;
        let mut plan = Self::default();
        for (id, p) in &play.plugins {
            if !name(id) {
                return Err(format!("invalid plugin ID {id}"));
            }
            if p.manifest.abi==simulation::ABI {
                plan.install_v2(id,p,play.plugin_budgets.get(id)).map_err(|e|format!("game.play.plugins.{id}: {e}"))?;
                continue;
            }
            let kernel = Kernel::compile(p).map_err(|e| format!("game.play.plugins.{id}: {e}"))?;
            plan.0.insert(id.clone(), Arc::new(kernel));
        }
        plan.bind_inputs(play)?;
        Ok(plan)
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty() && self.1.is_empty()
    }
}
fn name(id: &str) -> bool {
    valid_id(id) && !matches!(id, "constructor" | "prototype" | "__proto__")
}

/// A separate budget for each of the world and SDK request batches.
#[derive(Default)]
pub(crate) struct Batch {
    calls: usize,
    fuel: u64,
}
impl Batch {
    pub fn call(
        &mut self,
        stage: &crate::Stage,
        tick: u32,
        seed: u32,
        r: &Request,
    ) -> Result<Reply> {
        let plan = stage.plugins.as_ref().map_err(Clone::clone)?;
        let id = &r.plugin;
        let kernel = plan
            .0
            .get(id)
            .ok_or_else(|| format!("uninstalled plugin {id}"))?;
        self.calls += 1;
        // Reserve the whole declared fuel before invoking any guest code.
        self.fuel += kernel.limits.fuel;
        if self.calls > MAX_CALLS || self.fuel > MAX_FUEL_PER_BATCH {
            return Err("plugin batch exceeds 16 calls or 1000000 reserved fuel".into());
        }
        kernel
            .call(id, tick, seed, &r.args)
            .map(|v| v.result)
            .map_err(|e| format!("plugin {id}: {e}"))
    }
}
impl crate::Arcade {
    pub(crate) fn call_plugins(
        &mut self,
        stage: &crate::Stage,
        tick: u32,
        seed: u32,
        calls: Map<String, Request>,
    ) -> Result<()> {
        self.plugins.clear();
        let mut batch = Batch::default();
        for (key, r) in calls {
            if !name(&key) {
                return Err(format!("invalid plugin request key {key}"));
            }
            self.plugins.insert(key, batch.call(stage, tick, seed, &r)?);
        }
        Ok(())
    }
}
