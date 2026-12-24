//! Policy owns the labels and explanations. The engine stamps the tick and
//! captures the pre-write observation, including all facts used that tick.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Condition {
    pub name: String,
    pub passed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<Value>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged, deny_unknown_fields)]
pub enum Alternative {
    Id(String),
    Detail { name: String, reason: String },
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Decision {
    pub agent: String,
    pub selected: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub conditions: Vec<Condition>,
    #[serde(default)]
    pub rejected: Vec<Alternative>,
    #[serde(default)]
    pub inputs: Map<String, Value>,
}

fn label(v: &str) -> bool {
    !v.trim().is_empty() && v.len() <= 128
}
impl Decision {
    fn validate(&self) -> Result<()> {
        let mut unique = Set::new();
        if !name(&self.agent)
            || !label(&self.selected)
            || self.conditions.len() > 256
            || self.rejected.len() > 256
            || self.inputs.len() > 256
            || self.reason.as_ref().is_some_and(|v| v.len() > 4096)
            || self
                .conditions
                .iter()
                .any(|c| !label(&c.name) || !unique.insert(&c.name))
            || self.rejected.iter().any(|v| match v {
                Alternative::Id(v) => !label(v),
                Alternative::Detail { name, reason } => {
                    !label(name) || reason.trim().is_empty() || reason.len() > 4096
                }
            })
            || serde_json::to_vec(self).map_or(usize::MAX, |v| v.len()) > 65_536
        {
            return Err(format!(
                "npc.decisions.{}: invalid trace. Use unique named conditions, named alternatives and at most 65536 bytes",
                self.agent
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Trace {
    pub tick: u32,
    pub agent: String,
    pub selected: String,
    pub reason: Option<String>,
    pub conditions: Vec<Condition>,
    pub rejected: Vec<Alternative>,
    pub inputs: Map<String, Value>,
    pub observed: Observation,
}

/// History is immutable once published. Staging a tick or retaining a replay
/// checkpoint only clones pointers to older records.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct History(pub(super) Vec<Arc<Trace>>);
impl Serialize for History {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.collect_seq(self.0.iter().map(AsRef::as_ref))
    }
}
impl<'de> Deserialize<'de> for History {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let list = Vec::<Trace>::deserialize(d)?;
        if list.len() > world::budgets::SAFE_MAX_COUNT {
            return Err(serde::de::Error::custom(
                "NPC trace history outside capacity",
            ));
        }
        Ok(Self(list.into_iter().map(Arc::new).collect()))
    }
}

impl NpcStorage {
    fn push_trace(state: &mut AgentState, tick: u32, depth: usize, d: Decision) {
        if depth == 0 {
            return;
        }
        if state.history.0.len() >= depth {
            state.history.0.remove(0);
        }
        state.history.0.push(Arc::new(Trace {
            tick,
            observed: state.view.clone(),
            agent: d.agent,
            selected: d.selected,
            reason: d.reason,
            conditions: d.conditions,
            rejected: d.rejected,
            inputs: d.inputs,
        }));
    }

    pub(super) fn record(&mut self, plan: &NpcPlan, decisions: Vec<Decision>) -> Result<()> {
        let mut seen = Set::new();
        let depth = plan.config.trace_depth;
        let tick = self.tick;
        for d in decisions {
            d.validate()?;
            let state = self
                .agents
                .get_mut(&d.agent)
                .ok_or_else(|| format!("npc.decisions: unknown agent {}", d.agent))?;
            if !state.view.decide {
                return Err(format!(
                    "npc.decisions.{}: decision is not due at tick {}",
                    d.agent, tick
                ));
            }
            if !seen.insert(d.agent.clone()) {
                return Err(format!("conflicting_write npc.decisions.{}", d.agent));
            }
            self.stats.decisions += 1;
            Self::push_trace(state, tick, depth, d);
        }
        // Automatically emit trace evidence for declarative policies unless
        // Psychoscript already supplied an explicit decision for this agent.
        for (id, state) in &mut self.agents {
            if let Some(auto) = state.pending_decision.take()
                && !seen.contains(id)
            {
                self.stats.decisions += 1;
                Self::push_trace(state, tick, depth, auto);
            }
        }
        Ok(())
    }
}
