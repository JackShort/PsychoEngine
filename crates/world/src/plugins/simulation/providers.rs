//! Typed replacements for built-in algorithms. Each registered slot is
//! exclusive. The engine never selects an algorithm by plugin load order.
use super::*;
use guest::View;
use program::Program;
use std::cell::Cell;

pub const SURFACE: &str = "water.surface";
pub const RENDER: &str = "water.render";
pub const ATMOSPHERE: &str = "atmosphere.field";
pub const MAX_QUERIES: u32 = 1_048_576;
pub const MAX_COPY: u64 = 1024 * 1024 * 1024;

#[derive(Default, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Providers {
    #[serde(rename = "water.surface", skip_serializing_if = "Option::is_none")]
    pub surface: Option<Query>,
    #[serde(rename = "water.render", skip_serializing_if = "Option::is_none")]
    pub render: Option<Draw>,
    #[serde(rename = "atmosphere.field", skip_serializing_if = "Option::is_none")]
    pub atmosphere: Option<crate::climate::field::Provider>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub version: u32,
    pub method: String,
    #[serde(default)]
    pub outside: Outside,
}
#[derive(Default, Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Outside {
    #[default]
    Builtin,
    Dry,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Draw {
    pub version: u32,
    pub pass: String,
}

impl Providers {
    pub fn is_empty(&self) -> bool {
        self.surface.is_none() && self.render.is_none() && self.atmosphere.is_none()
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
        [
            (SURFACE, self.surface.is_some()),
            (RENDER, self.render.is_some()),
            (ATMOSPHERE, self.atmosphere.is_some()),
        ]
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
        plugin: &Plugin,
        spec: &Simulation,
        required: &mut Set<String>,
    ) -> Result<()> {
        let m = &plugin.manifest;
        if let Some(q) = &self.surface {
            let method = spec
                .methods
                .get(&q.method)
                .ok_or("water.surface requires a declared query method")?;
            let shape = |layout: &Map<String, Field>, expected: &[(&str, Kind)]| {
                layout.len() == expected.len()
                    && expected.iter().all(|(name, kind)| {
                        layout
                            .get(*name)
                            .is_some_and(|f| f.kind == *kind && f.count.is_none())
                    })
            };
            use Kind::*;
            if q.version != 1
                || method.mode != Mode::Query
                || !shape(&method.params, &[("point", Vec3)])
                || !shape(
                    &method.results,
                    &[
                        ("height", F32),
                        ("normal", Vec3),
                        ("velocity", Vec3),
                        ("foam", F32),
                        ("wet", Bool),
                    ],
                )
            {
                return Err("water.surface v1 requires query (point:vec3) -> (height:f32,normal:vec3,velocity:vec3,foam:f32,wet:bool)".into());
            }
            if !m.imports.contains("psy_v2.param") || !m.imports.contains("psy_v2.result") {
                return Err("water.surface requires method.read and method.write imports".into());
            }
            required.insert(SURFACE.into());
        }
        if let Some(d) = &self.render {
            let valid = m.gpu.as_ref().is_some_and(|graph| {
                graph
                    .passes
                    .iter()
                    .any(|p| p.id == d.pass && p.stage == crate::extension_gpu::Stage::Draw)
            });
            if d.version != 1 || !valid {
                return Err("water.render v1 requires an existing GPU draw pass".into());
            }
            required.insert(RENDER.into());
        }
        for grant in [SURFACE, RENDER] {
            if required.contains(grant) && !m.capabilities.contains(grant) {
                return Err(format!("provider requires capability {grant}"));
            }
        }
        Ok(())
    }
}
pub fn catalog() -> Value {
    json!({
        (SURFACE):{"version":1,"grant":SURFACE,"kind":"query","params":{"point":"vec3"},
        "results":{"height":"f32","normal":"vec3","velocity":"vec3","foam":"f32","wet":"bool"},
        "outside":["builtin","dry"],"default":"builtin","maxQueries":MAX_QUERIES,"maxFuel":MAX_PHASE_FUEL,"maxCopyBytes":MAX_COPY},
        (RENDER):{"version":1,"grant":RENDER,"kind":"pass","stage":"draw","default":"builtin"},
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

/// A request has no host back-edge to this interface. Guest terrain.sample
/// reads only base geometry. Calls share a deterministic bounded ledger.
#[derive(Copy, Clone)]
pub struct Water<'a> {
    owner: &'a str,
    slot: &'a Query,
    program: &'a Program,
    view: View<'a>,
    instance: &'a Instance,
    budget: &'a Budget,
}
pub(crate) enum Pick<'a> {
    Builtin,
    Dry,
    Surface(crate::water::Surface<'a>),
}
impl<'a> Water<'a> {
    pub(super) fn bind(view: View<'a>, storage: &'a Storage, budget: &'a Budget) -> Option<Self> {
        if storage.is_empty() {
            return None;
        }
        let plan = view.portfolio().ok()?;
        let (id, p, slot) = plan
            .programs
            .iter()
            .find_map(|(id, p)| Some((id, p, p.providers.surface.as_ref()?)))?;
        Some(Self {
            owner: id,
            slot,
            program: p,
            view,
            instance: storage.0.get(id)?,
            budget,
        })
    }
    pub(crate) fn query(self, point: [f32; 3]) -> Result<Pick<'a>> {
        let p = self.program;
        let name = &self.slot.method;
        let mut used = self.budget.usage();
        used.queries += 1;
        used.copy_bytes += u64::from(p.state_bytes) + u64::from(p.limits.memory_pages) * 65536;
        if used.queries > MAX_QUERIES
            || used.copy_bytes > MAX_COPY
            || used.fuel + p.methods[name].fuel > MAX_PHASE_FUEL
        {
            return Err(format!(
                "{} water.surface provider query budget exceeded",
                self.owner
            ));
        }
        let effect = p
            .invoke(
                self.view,
                &self.view.portfolio()?.symbols,
                self.instance,
                wire::key(name),
                Some((&p.methods[name], &json!({"point":point}))),
            )
            .map_err(|e| format!("water.surface {}.{}: {e}", self.owner, name))?;
        used.fuel += effect.cost.fuel;
        used.host_calls += u64::from(effect.cost.host_calls);
        self.budget.0.set(used);
        let s: SurfaceResult = serde_json::from_value(effect.result)
            .map_err(|e| format!("water.surface invalid result: {e}"))?;
        if !s.wet {
            return Ok(match self.slot.outside {
                Outside::Builtin => Pick::Builtin,
                Outside::Dry => Pick::Dry,
            });
        }
        let n = glam::Vec3::from_array(s.normal).normalize_or_zero();
        if !(0.0..=1.0).contains(&s.foam)
            || n.y <= 0.0
            || !n.is_finite()
            || s.height.abs() > 10000.
            || s.velocity.iter().any(|v| v.abs() > 10000.)
        {
            return Err("water.surface needs finite height and velocity within ±10000, upward normal and foam 0–1".into());
        }
        Ok(Pick::Surface(crate::water::Surface {
            id: self.owner,
            kind: crate::water::Kind::Ocean,
            body: usize::MAX,
            height: s.height,
            normal: n,
            velocity: s.velocity.into(),
            foam: s.foam,
            wake: 0.,
            edge: 1.0e6,
            density: 1.,
            drag: 2.5,
        }))
    }
}
#[derive(Deserialize)]
struct SurfaceResult {
    height: f32,
    normal: [f32; 3],
    velocity: [f32; 3],
    foam: f32,
    wet: bool,
}
impl crate::Arcade {
    pub fn water_provider<'a>(
        &'a self,
        stage: &'a crate::Stage,
        tick: u32,
        seed: u32,
        budget: &'a Budget,
    ) -> Option<Water<'a>> {
        if self.extensions.is_empty() {
            return None;
        }
        Water::bind(View::new(self, stage, tick, seed), &self.extensions, budget)
    }
    pub(crate) fn step_bodies(
        &mut self,
        stage: &crate::Stage,
        tick: u32,
        seed: u32,
        locks: &crate::Locks,
        budget: &Budget,
    ) -> Result<()> {
        // The legacy Wasm provider reads one frozen pre-step body set. Preserve it only
        // in simulations with a Wasm water provider and buoyant bodies.
        if let Some(bound) = self.water_provider(stage, tick, seed, budget)
            && self.physics.uses_buoyancy()
        {
            let native_water = self.native_water_field(stage);
            let mut bodies = self.physics.clone();
            bodies.step_locked(
                &stage.terrain,
                stage.water_y,
                tick,
                locks,
                Some(bound),
                native_water,
            )?;
            self.physics = bodies;
            Ok(())
        } else {
            // Native compiled WaterField borrows `self.native_states` disjointly from
            // `&mut self.physics`: zero physics clone, zero Wasmi overhead.
            let native_water = stage.native_plugins.iter().find_map(|plugin| {
                let state = self.native_states.get_raw(plugin.id())?;
                plugin.water_field(state)
            });
            self.physics.step_locked(
                &stage.terrain,
                stage.water_y,
                tick,
                locks,
                None,
                native_water,
            )
        }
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
