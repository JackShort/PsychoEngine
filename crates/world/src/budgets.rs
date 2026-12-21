//! Project-level authoritative budget overrides (`game.budgets`).
//!
//! Follows a sparse-override design: omitted fields retain engine defaults,
//! optional named profiles select coherent presets, and explicit fields win
//! over profile values. All limits are validated before launch/export and stay
//! deterministic across machines (never mutated by host hardware capabilities).

use crate::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const DEFAULT_SDK_SLOTS: usize = 1_024;
pub const MAX_SDK_SLOTS: usize = 16_384;
pub const DEFAULT_RECEIVING_ACTORS: usize = 512;
pub const MAX_RECEIVING_ACTORS: usize = 4_096;
pub const DEFAULT_ACTOR_CHANGES: usize = 512;
pub const MAX_ACTOR_CHANGES: usize = 4_096;

pub const DEFAULT_GEOMETRY_VERTICES: usize = 2_400_000;
pub const MAX_GEOMETRY_VERTICES: usize = 8_000_000;
pub const DEFAULT_GEOMETRY_INDICES: usize = 5_400_000;
pub const MAX_GEOMETRY_INDICES: usize = 18_000_000;

pub const DEFAULT_PARTICLE_EMITTERS: usize = 128;
pub const MAX_PARTICLE_EMITTERS: usize = 2_048;
pub const DEFAULT_PARTICLE_SLOTS: u32 = 32_768;
pub const MAX_PARTICLE_SLOTS: u32 = 262_144;
pub const DEFAULT_PARTICLE_PER_EMITTER: u32 = 8_192;
pub const MAX_PARTICLE_PER_EMITTER: u32 = 65_536;

/// Fraction of a configured budget at or above which telemetry/export reports emit a warning.
pub const WARN_RATIO: f64 = 0.85;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Budgets {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub simulation: Option<SimulationBudgets>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub geometry: Option<GeometryBudgets>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub particles: Option<ParticleBudgets>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct SimulationBudgets {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sdk_slots: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receiving_actors: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actor_changes: Option<usize>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct GeometryBudgets {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vertices: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indices: Option<usize>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct ParticleBudgets {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emitters: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slots: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub per_emitter: Option<u32>,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedBudgets {
    pub simulation: ResolvedSimulationBudgets,
    pub geometry: ResolvedGeometryBudgets,
    pub particles: ResolvedParticleBudgets,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedSimulationBudgets {
    pub sdk_slots: usize,
    pub receiving_actors: usize,
    pub actor_changes: usize,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedGeometryBudgets {
    pub vertices: usize,
    pub indices: usize,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedParticleBudgets {
    pub emitters: usize,
    pub slots: u32,
    pub per_emitter: u32,
}

impl Default for ResolvedSimulationBudgets {
    fn default() -> Self {
        Self {
            sdk_slots: DEFAULT_SDK_SLOTS,
            receiving_actors: DEFAULT_RECEIVING_ACTORS,
            actor_changes: DEFAULT_ACTOR_CHANGES,
        }
    }
}

impl Default for ResolvedGeometryBudgets {
    fn default() -> Self {
        Self {
            vertices: DEFAULT_GEOMETRY_VERTICES,
            indices: DEFAULT_GEOMETRY_INDICES,
        }
    }
}

impl Default for ResolvedParticleBudgets {
    fn default() -> Self {
        Self {
            emitters: DEFAULT_PARTICLE_EMITTERS,
            slots: DEFAULT_PARTICLE_SLOTS,
            per_emitter: DEFAULT_PARTICLE_PER_EMITTER,
        }
    }
}

impl Default for ResolvedBudgets {
    fn default() -> Self {
        Self {
            simulation: ResolvedSimulationBudgets::default(),
            geometry: ResolvedGeometryBudgets::default(),
            particles: ResolvedParticleBudgets::default(),
        }
    }
}

impl ResolvedSimulationBudgets {
    /// Deterministic Psychoscript VM resource scale factor (1x at default 512,
    /// scaling up to 8x at 4,096 actors so larger per-tick budgets can execute).
    pub fn vm_scale(self) -> u32 {
        self.receiving_actors
            .max(self.actor_changes)
            .div_ceil(DEFAULT_ACTOR_CHANGES)
            .clamp(1, 8) as u32
    }
}

impl ResolvedBudgets {
    pub fn profile(name: &str) -> Result<Self> {
        match name {
            "default" => Ok(Self::default()),
            "tactical" | "large" => Ok(Self {
                simulation: ResolvedSimulationBudgets {
                    sdk_slots: MAX_SDK_SLOTS,
                    receiving_actors: MAX_RECEIVING_ACTORS,
                    actor_changes: MAX_ACTOR_CHANGES,
                },
                geometry: ResolvedGeometryBudgets {
                    vertices: MAX_GEOMETRY_VERTICES,
                    indices: MAX_GEOMETRY_INDICES,
                },
                particles: ResolvedParticleBudgets {
                    emitters: 512,
                    slots: DEFAULT_PARTICLE_SLOTS,
                    per_emitter: DEFAULT_PARTICLE_PER_EMITTER,
                },
            }),
            other => Err(format!(
                "unknown game.budgets.profile {other:?}; choose \"default\", \"tactical\" or \"large\""
            )),
        }
    }
}

impl Budgets {
    pub fn is_empty(&self) -> bool {
        self.profile.is_none()
            && self.simulation.is_none()
            && self.geometry.is_none()
            && self.particles.is_none()
    }

    pub fn resolve(&self) -> Result<ResolvedBudgets> {
        let mut out = match self.profile.as_deref() {
            Some(name) => ResolvedBudgets::profile(name)?,
            None => ResolvedBudgets::default(),
        };
        if let Some(sim) = &self.simulation {
            if let Some(v) = sim.sdk_slots {
                if !(1..=MAX_SDK_SLOTS).contains(&v) {
                    return Err(format!(
                        "game.budgets.simulation.sdkSlots must be in 1..={MAX_SDK_SLOTS}, got {v}"
                    ));
                }
                out.simulation.sdk_slots = v;
            }
            if let Some(v) = sim.receiving_actors {
                if !(1..=MAX_RECEIVING_ACTORS).contains(&v) {
                    return Err(format!(
                        "game.budgets.simulation.receivingActors must be in 1..={MAX_RECEIVING_ACTORS}, got {v}"
                    ));
                }
                out.simulation.receiving_actors = v;
            }
            if let Some(v) = sim.actor_changes {
                if !(1..=MAX_ACTOR_CHANGES).contains(&v) {
                    return Err(format!(
                        "game.budgets.simulation.actorChanges must be in 1..={MAX_ACTOR_CHANGES}, got {v}"
                    ));
                }
                out.simulation.actor_changes = v;
            }
        }
        if let Some(geom) = &self.geometry {
            if let Some(v) = geom.vertices {
                if !(1..=MAX_GEOMETRY_VERTICES).contains(&v) {
                    return Err(format!(
                        "game.budgets.geometry.vertices must be in 1..={MAX_GEOMETRY_VERTICES}, got {v}"
                    ));
                }
                out.geometry.vertices = v;
            }
            if let Some(v) = geom.indices {
                if !(1..=MAX_GEOMETRY_INDICES).contains(&v) {
                    return Err(format!(
                        "game.budgets.geometry.indices must be in 1..={MAX_GEOMETRY_INDICES}, got {v}"
                    ));
                }
                out.geometry.indices = v;
            }
        }
        if let Some(part) = &self.particles {
            if let Some(v) = part.emitters {
                if !(1..=MAX_PARTICLE_EMITTERS).contains(&v) {
                    return Err(format!(
                        "game.budgets.particles.emitters must be in 1..={MAX_PARTICLE_EMITTERS}, got {v}"
                    ));
                }
                out.particles.emitters = v;
            }
            if let Some(v) = part.slots {
                if !(1..=MAX_PARTICLE_SLOTS).contains(&v) {
                    return Err(format!(
                        "game.budgets.particles.slots must be in 1..={MAX_PARTICLE_SLOTS}, got {v}"
                    ));
                }
                out.particles.slots = v;
            }
            if let Some(v) = part.per_emitter {
                if !(1..=MAX_PARTICLE_PER_EMITTER).contains(&v) {
                    return Err(format!(
                        "game.budgets.particles.perEmitter must be in 1..={MAX_PARTICLE_PER_EMITTER}, got {v}"
                    ));
                }
                out.particles.per_emitter = v;
            }
            if out.particles.per_emitter > out.particles.slots {
                // If the user explicitly raised or lowered slots below the default perEmitter
                // without setting perEmitter, clamp perEmitter unless both were explicitly set.
                if part.per_emitter.is_some() {
                    return Err(format!(
                        "game.budgets.particles.perEmitter ({}) cannot exceed game.budgets.particles.slots ({})",
                        out.particles.per_emitter, out.particles.slots
                    ));
                }
                out.particles.per_emitter = out.particles.slots;
            }
        }
        Ok(out)
    }

    pub fn validate(&self) -> Result<()> {
        self.resolve().map(|_| ())
    }
}

/// Non-authoritative live usage and peak watermarks for F1 and diagnostic telemetry.
/// Never serialized into simulation state or hashed into replay digests.
#[derive(Clone, Debug, Default, Eq)]
pub struct BudgetTelemetry {
    pub sdk_slots: usize,
    pub sdk_slots_peak: usize,
    pub receiving_actors: usize,
    pub receiving_actors_peak: usize,
    pub actor_changes: usize,
    pub actor_changes_peak: usize,
    pub bodies_total: usize,
    pub bodies_active: usize,
    pub bodies_sleeping: usize,
    pub bodies_static: usize,
}

impl PartialEq for BudgetTelemetry {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl BudgetTelemetry {
    pub fn record_sdk_slots(&mut self, count: usize) {
        self.sdk_slots = count;
        self.sdk_slots_peak = self.sdk_slots_peak.max(count);
    }

    pub fn record_receiving(&mut self, count: usize) {
        self.receiving_actors = count;
        self.receiving_actors_peak = self.receiving_actors_peak.max(count);
    }

    pub fn record_changes(&mut self, count: usize) {
        self.actor_changes = count;
        self.actor_changes_peak = self.actor_changes_peak.max(count);
    }

    pub fn record_physics(&mut self, total: usize, active: usize, sleeping: usize, static_bodies: usize) {
        self.bodies_total = total;
        self.bodies_active = active;
        self.bodies_sleeping = sleeping;
        self.bodies_static = static_bodies;
    }

    pub fn report(&self, budgets: ResolvedBudgets) -> Value {
        let mut warnings = Vec::new();
        let mut check = |name: &str, current: usize, peak: usize, limit: usize| {
            let ratio = if limit > 0 { peak as f64 / limit as f64 } else { 0. };
            if ratio >= WARN_RATIO {
                warnings.push(format!(
                    "{name} reached {peak}/{limit} ({:.0}% of configured limit)",
                    ratio * 100.
                ));
            }
            json!({"current": current, "peak": peak, "limit": limit})
        };
        let sim = budgets.simulation;
        let sdk_slots = check("simulation.sdkSlots", self.sdk_slots, self.sdk_slots_peak, sim.sdk_slots);
        let receiving = check(
            "simulation.receivingActors",
            self.receiving_actors,
            self.receiving_actors_peak,
            sim.receiving_actors,
        );
        let changes = check(
            "simulation.actorChanges",
            self.actor_changes,
            self.actor_changes_peak,
            sim.actor_changes,
        );
        let bodies_limit = crate::physics::MAX_BODIES;
        if bodies_limit > 0 && self.bodies_total as f64 / bodies_limit as f64 >= WARN_RATIO {
            warnings.push(format!(
                "physics.bodies reached {}/{bodies_limit} ({:.0}%)",
                self.bodies_total,
                self.bodies_total as f64 * 100. / bodies_limit as f64
            ));
        }
        json!({
            "limits": budgets,
            "simulation": {
                "sdkSlots": sdk_slots,
                "receivingActors": receiving,
                "actorChanges": changes,
            },
            "physics": {
                "total": self.bodies_total,
                "active": self.bodies_active,
                "sleeping": self.bodies_sleeping,
                "static": self.bodies_static,
                "limit": bodies_limit,
            },
            "warnings": warnings,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_profiles_resolve_deterministically() {
        let def = Budgets::default().resolve().unwrap();
        assert_eq!(def.simulation.sdk_slots, 1_024);
        assert_eq!(def.simulation.receiving_actors, 512);
        assert_eq!(def.simulation.actor_changes, 512);
        assert_eq!(def.simulation.vm_scale(), 1);
        assert_eq!(def.geometry.vertices, 2_400_000);
        assert_eq!(def.geometry.indices, 5_400_000);
        assert_eq!(def.particles.emitters, 128);
        assert_eq!(def.particles.slots, 32_768);
        assert_eq!(def.particles.per_emitter, 8_192);

        let tactical: Budgets = serde_json::from_value(json!({
            "profile": "tactical",
            "particles": { "emitters": 640 }
        }))
        .unwrap();
        let r = tactical.resolve().unwrap();
        assert_eq!(r.simulation.sdk_slots, 16_384);
        assert_eq!(r.simulation.receiving_actors, 4_096);
        assert_eq!(r.simulation.actor_changes, 4_096);
        assert_eq!(r.simulation.vm_scale(), 8);
        assert_eq!(r.geometry.vertices, 8_000_000);
        assert_eq!(r.geometry.indices, 18_000_000);
        assert_eq!(r.particles.emitters, 640);
        assert_eq!(r.particles.slots, 32_768);
    }

    #[test]
    fn invalid_budget_overrides_are_rejected_with_field_names() {
        for raw in [
            json!({"profile": "ultra"}),
            json!({"simulation": {"sdkSlots": 0}}),
            json!({"simulation": {"sdkSlots": 16385}}),
            json!({"simulation": {"receivingActors": 4097}}),
            json!({"simulation": {"actorChanges": 4097}}),
            json!({"geometry": {"vertices": 8000001}}),
            json!({"geometry": {"indices": 18000001}}),
            json!({"particles": {"emitters": 2049}}),
            json!({"particles": {"slots": 262145}}),
            json!({"particles": {"slots": 100, "perEmitter": 101}}),
        ] {
            let b: Budgets = serde_json::from_value(raw.clone()).unwrap();
            assert!(b.resolve().is_err(), "expected error for {raw}");
        }
        // Lowering slots alone clamps perEmitter safely.
        let low: Budgets = serde_json::from_value(json!({"particles": {"slots": 100}})).unwrap();
        let resolved = low.resolve().unwrap();
        assert_eq!(resolved.particles.slots, 100);
        assert_eq!(resolved.particles.per_emitter, 100);
    }

    fn scripted_project(actor_count: usize, receive: bool, budgets: Option<Budgets>, script: &str) -> crate::Project {
        let mut p = crate::fixtures::example();
        p.game.armies.clear();
        p.game.budgets = budgets;
        p.game.play = Some(crate::Play::default());
        p.scripts.insert(p.game.rules.clone(), script.into());
        p.scene.entities.clear();
        p.scene.entities.push(serde_json::from_value(json!({
            "id": "cam",
            "name": "Cam",
            "components": {
                "Transform": {"translation": [0, 10, 20]},
                "Camera": {"fov": 49, "target": [0, 0, 0]}
            }
        })).unwrap());
        for i in 0..actor_count {
            p.scene.entities.push(serde_json::from_value(json!({
                "id": format!("a{i}"),
                "name": format!("Actor {i}"),
                "components": {
                    "Transform": {"translation": [i as f32 * 0.5, 0, 0]},
                    "Driver": {"receive": receive},
                    "Visual": {"kind": "box"}
                }
            })).unwrap());
        }
        p
    }

    #[test]
    fn simulation_receiving_and_change_budgets_enforce_and_support_batches_and_section_masks() {
        // 1) receivingActors: 3 actors fails at limit 2, passes at limit 3.
        let noop = "return { step() { return {}; } };";
        let code = crate::cook_rules(noop).unwrap();
        let tight = Budgets {
            simulation: Some(SimulationBudgets {
                receiving_actors: Some(2),
                ..Default::default()
            }),
            ..Default::default()
        };
        let p_fail = scripted_project(3, true, Some(tight), noop);
        let mut run_fail = crate::Run::new(&p_fail, &code, 1, crate::PLAYER_NONE).unwrap();
        let err = run_fail.step().unwrap_err();
        assert!(err.contains("simulation.receivingActors") && err.contains("3") && err.contains("limit 2"), "{err}");

        let ok_budget = Budgets {
            simulation: Some(SimulationBudgets {
                receiving_actors: Some(3),
                ..Default::default()
            }),
            ..Default::default()
        };
        let p_ok = scripted_project(3, true, Some(ok_budget), noop);
        let mut run_ok = crate::Run::new(&p_ok, &code, 1, crate::PLAYER_NONE).unwrap();
        run_ok.step().unwrap();
        let tel = run_ok.budget_telemetry();
        assert_eq!(tel["simulation"]["receivingActors"]["current"], 3);
        assert_eq!(tel["simulation"]["receivingActors"]["peak"], 3);
        assert_eq!(tel["simulation"]["receivingActors"]["limit"], 3);
        assert!(!tel["warnings"].as_array().unwrap().is_empty());

        // 2) actorChanges + actorBatches distinct actor counting + sectionMask update.
        let batch_script = r#"return { step(f) {
            return {
                actors: { a0: { visible: true } },
                actorBatches: [{
                    ids: ["a0", "a1", "a2"],
                    translations: [[1, 0, 0], [2, 0, 0], [3, 0, 0]],
                    sectionMasks: [4294967294, 4294967293, 4294967291]
                }]
            };
        } };"#;
        let batch_code = crate::cook_rules(batch_script).unwrap();
        // 3 distinct actors (a0 overlaps actors & actorBatches) fails at limit 2, passes at limit 3.
        let p_batch_fail = scripted_project(4, false, Some(Budgets {
            simulation: Some(SimulationBudgets { actor_changes: Some(2), ..Default::default() }),
            ..Default::default()
        }), batch_script);
        let mut r_bf = crate::Run::new(&p_batch_fail, &batch_code, 1, crate::PLAYER_NONE).unwrap();
        let err = r_bf.step().unwrap_err();
        assert!(err.contains("simulation.actorChanges") && err.contains("3") && err.contains("limit 2"), "{err}");

        let p_batch_ok = scripted_project(4, false, Some(Budgets {
            simulation: Some(SimulationBudgets { actor_changes: Some(3), ..Default::default() }),
            ..Default::default()
        }), batch_script);
        let mut r_bo = crate::Run::new(&p_batch_ok, &batch_code, 1, crate::PLAYER_NONE).unwrap();
        r_bo.step().unwrap();
        let p0 = r_bo.state.presentation("a0", 1.).unwrap();
        let p2 = r_bo.state.presentation("a2", 1.).unwrap();
        assert_eq!(p0.translation, [1., 0., 0.]);
        assert_eq!(p0.section_mask, !1u32);
        assert_eq!(p2.section_mask, !4u32);
        assert_eq!(r_bo.budget_telemetry()["simulation"]["actorChanges"]["peak"], 3);

        // Distinct budgets produce distinct simulation_id(), and replay restore matches.
        assert_ne!(p_batch_fail.simulation_id(), p_batch_ok.simulation_id());
        let rec = r_bo.recording();
        let mut replay = crate::Run::new(&p_batch_ok, &batch_code, 1, crate::PLAYER_NONE).unwrap();
        replay.restore(&rec).unwrap();
        assert_eq!(replay.state.digest(), r_bo.state.digest());
    }

    #[test]
    fn sdk_slot_budget_is_configurable_and_reports_observed_and_limit() {
        let script = "return { step() { return {}; } };";
        let code = crate::cook_rules(script).unwrap();
        let make = |n: usize, limit: usize| {
            let mut p = scripted_project(n, false, Some(Budgets {
                simulation: Some(SimulationBudgets { sdk_slots: Some(limit), ..Default::default() }),
                ..Default::default()
            }), script);
            p.game.play.as_mut().unwrap().sdk = Some(serde_json::from_value(json!({"version": 1})).unwrap());
            p
        };
        let p_ok = make(4, 4);
        let run = crate::Run::new(&p_ok, &code, 1, crate::PLAYER_NONE).unwrap();
        assert_eq!(run.budget_telemetry()["simulation"]["sdkSlots"]["current"], 4);

        let p_fail = make(5, 4);
        let err = crate::Run::new(&p_fail, &code, 1, crate::PLAYER_NONE).err().unwrap();
        assert!(err.contains("simulation.sdkSlots") && err.contains("5") && err.contains("limit 4"), "{err}");
    }

    #[test]
    fn particle_emitter_and_slot_budgets_honor_defaults_and_overrides() {
        let make = |count: usize, cap: u32, budgets: Option<Budgets>| {
            let mut p = crate::fixtures::example();
            p.game.budgets = budgets;
            p.scene.entities.clear();
            p.game.armies.clear();
            for i in 0..count {
                p.scene.entities.push(serde_json::from_value(json!({
                    "id": format!("e{i}"),
                    "name": format!("Emitter {i}"),
                    "components": {
                        "Emitter": {
                            "kind": "smoke",
                            "color": "#cccccc",
                            "rate": 5.0,
                            "simulation": { "capacity": cap, "lifetime": 2.0 }
                        }
                    }
                })).unwrap());
            }
            p
        };
        // Default: 128 passes, 129 fails with emitter.capacity.
        assert!(make(128, 1, None).validate().is_ok());
        let err_129 = make(129, 1, None).validate().unwrap_err();
        assert!(err_129.contains("emitter.capacity") && err_129.contains("129"), "{err_129}");

        // Override to 512 emitters: 512 passes, 513 fails.
        let b512 = Budgets {
            particles: Some(ParticleBudgets { emitters: Some(512), ..Default::default() }),
            ..Default::default()
        };
        assert!(make(512, 1, Some(b512.clone())).validate().is_ok());
        let err_513 = make(513, 1, Some(b512)).validate().unwrap_err();
        assert!(err_513.contains("emitter.capacity") && err_513.contains("513"), "{err_513}");

        // Override slots and perEmitter independently.
        let high_slots = Budgets {
            particles: Some(ParticleBudgets { slots: Some(65_536), per_emitter: Some(16_384), ..Default::default() }),
            ..Default::default()
        };
        assert!(make(4, 16_384, Some(high_slots.clone())).validate().is_ok());
        assert!(make(5, 16_384, Some(high_slots)).validate().is_err());
    }
}
