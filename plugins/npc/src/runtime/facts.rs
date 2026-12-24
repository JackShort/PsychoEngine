//! Memory is typed by the project. Entity values and optional subjects carry
//! generations so a recycled slot cannot inherit a predecessor's identity.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum Reference {
    Id(String),
    Handle(Handle),
}
impl Reference {
    fn resolve(&self, s: &Scope<'_>) -> Result<Handle> {
        match self {
            Self::Id(id) => s.handle(id),
            Self::Handle(h) if s.live(h) => Ok(h.clone()),
            Self::Handle(h) => Err(format!("stale_reference {}#{}", h.id, h.generation)),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Write {
    pub agent: String,
    pub key: String,
    pub value: Value,
    #[serde(default)]
    pub ttl: Option<u32>,
    #[serde(default)]
    pub confidence: Option<f32>,
    #[serde(default)]
    pub subject: Option<Reference>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Forget {
    pub agent: String,
    pub key: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum Recipients {
    One(String),
    Many(Vec<String>),
}
impl Recipients {
    fn list(self) -> Vec<String> {
        match self {
            Self::One(id) => vec![id],
            Self::Many(rows) => rows,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Share {
    pub agent: String,
    pub key: String,
    pub to: Recipients,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Fact {
    #[serde(rename = "type")]
    pub kind: FactKind,
    pub value: Value,
    pub tick: u32,
    pub received: u32,
    pub expires: Option<u32>,
    pub confidence: f32,
    pub author: Handle,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_by: Option<Handle>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference: Option<Handle>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<Handle>,
}
impl Fact {
    fn create(s: &Scope<'_>, tick: u32, op: &Write, spec: &FactSpec) -> Result<Self> {
        let confidence = op.confidence.unwrap_or(1.);
        if !(0.0..=1.0).contains(&confidence) {
            return Err("confidence must be 0–1".into());
        }
        let ttl = op.ttl.or(spec.ttl);
        if ttl.is_some_and(|ttl| ttl < 1 || ttl > spec.ttl.unwrap_or(MAX_TICKS)) {
            return Err("ttl must be positive and within the fact declaration".into());
        }
        let author = s.handle(&op.agent)?;
        let subject = op.subject.as_ref().map(|v| v.resolve(s)).transpose()?;
        let mut reference = None;
        let v = &op.value;
        let value = match spec.kind {
            FactKind::Number => {
                let x = v
                    .as_f64()
                    .filter(|v| v.is_finite() && v.abs() <= 9_007_199_254_740_991.)
                    .ok_or("expected a finite number")?;
                json!(if x == 0. { 0. } else { x })
            }
            FactKind::Integer => {
                let x = v
                    .as_f64()
                    .filter(|v| v.fract() == 0. && v.abs() <= 9_007_199_254_740_991.)
                    .ok_or("expected a safe integer")?;
                json!(x as i64)
            }
            FactKind::Boolean => json!(v.as_bool().ok_or("expected a boolean")?),
            FactKind::String => json!(
                v.as_str()
                    .filter(|t| t.len() <= 65_536)
                    .ok_or("expected a string of at most 65536 bytes")?
            ),
            FactKind::Position => {
                let point: [f32; 3] = serde_json::from_value(v.clone())
                    .map_err(|_| "expected a world position [x,y,z]")?;
                if !coordinate(point) {
                    return Err("position outside ±100 km".into());
                }
                json!(point.map(zero))
            }
            FactKind::Entity => {
                let actor: Reference = serde_json::from_value(v.clone())
                    .map_err(|_| "expected an entity ID or handle")?;
                let h = actor.resolve(s)?;
                let id = json!(h.id);
                reference = Some(h);
                id
            }
        };
        Ok(Self {
            kind: spec.kind,
            value,
            tick,
            received: tick,
            expires: ttl.map(|n| tick + n),
            confidence: zero(confidence),
            author,
            shared_by: None,
            reference,
            subject,
        })
    }
    /// Local updates take precedence. Resolve multiple incoming messages by
    /// freshness, confidence, and finally stable author and sender handles.
    fn stronger_than(&self, previous: &Self) -> bool {
        self.tick
            .cmp(&previous.tick)
            .then_with(|| self.confidence.total_cmp(&previous.confidence))
            .then_with(|| previous.author.cmp(&self.author))
            .then_with(|| previous.shared_by.cmp(&self.shared_by))
            .is_gt()
    }
}

impl NpcStorage {
    pub(super) fn prune(&mut self, s: &Scope<'_>, tick: u32) {
        for a in self.agents.values_mut() {
            a.view.facts.retain(|_, f| {
                if f.expires.is_some_and(|t| t <= tick) {
                    self.stats.expired += 1;
                    return false;
                }
                if f.reference.as_ref().is_some_and(|h| !s.live(h))
                    || f.subject.as_ref().is_some_and(|h| !s.live(h))
                {
                    self.stats.invalidated += 1;
                    return false;
                }
                true
            });
            a.view
                .visible
                .retain(|v| s.generation(&v.id) == Some(v.generation));
            a.view
                .proximity
                .retain(|v| s.generation(&v.id) == Some(v.generation));
        }
    }

    pub(super) fn write_facts(
        &mut self,
        s: &Scope<'_>,
        write: Vec<Write>,
        forget: Vec<Forget>,
        share: Vec<Share>,
    ) -> Result<()> {
        let config = &s.plan.config;
        let mut local = Set::new();
        let spec = |key: &str| {
            config
                .facts
                .get(key)
                .ok_or_else(|| format!("npc: undeclared fact {key}"))
        };
        let mut claim = |id: &str, key: &str| -> Result<()> {
            if !local.insert((id.to_owned(), key.to_owned())) {
                return Err(format!("conflicting_write npc.{id}.{key}"));
            }
            Ok(())
        };
        for op in write {
            claim(&op.agent, &op.key)?;
            let fact = Fact::create(s, self.tick, &op, spec(&op.key)?)
                .map_err(|e| format!("npc.write.{}.{}: {e}", op.agent, op.key))?;
            let a = self
                .agents
                .get_mut(&op.agent)
                .ok_or_else(|| format!("npc.write: no active agent {}", op.agent))?;
            a.view.facts.insert(op.key, fact);
        }
        for op in forget {
            claim(&op.agent, &op.key)?;
            spec(&op.key)?;
            self.agents
                .get_mut(&op.agent)
                .ok_or_else(|| format!("npc.forget: no active agent {}", op.agent))?
                .view
                .facts
                .remove(&op.key);
        }
        // Freeze senders after their local updates. This forbids an accidental
        // relay through a later agent in the same batch.
        let mut deliveries = Map::<(String, String), Fact>::new();
        let mut count = 0;
        for op in share {
            let mode = spec(&op.key)?.share;
            if mode == Sharing::Private {
                return Err(format!("npc.share: {} is private", op.key));
            }
            let sender = self
                .agents
                .get(&op.agent)
                .ok_or_else(|| format!("npc.share: no sender {}", op.agent))?;
            let mut sent = sender
                .view
                .facts
                .get(&op.key)
                .ok_or_else(|| format!("npc.share: {} has no {}", op.agent, op.key))?
                .clone();
            sent.shared_by = Some(s.handle(&op.agent)?);
            sent.received = self.tick;
            let targets = op.to.list();
            count += targets.len();
            if targets.is_empty() || count > MAX_ACTIONS {
                return Err(format!("npc.share expects 1–{MAX_ACTIONS} total recipients"));
            }
            for target in targets {
                let recipient = self
                    .agents
                    .get(&target)
                    .ok_or_else(|| format!("npc.share: no active recipient {target}"))?;
                if target == op.agent {
                    return Err("npc.share requires a different recipient".into());
                }
                if mode == Sharing::Team
                    && (sender.view.team.is_none() || sender.view.team != recipient.view.team)
                {
                    return Err(format!("npc.share: {target} is outside the sender's team"));
                }
                let slot = (target, op.key.clone());
                if local.contains(&slot)
                    || deliveries
                        .get(&slot)
                        .is_some_and(|old| !sent.stronger_than(old))
                {
                    continue;
                }
                deliveries.insert(slot, sent.clone());
            }
        }
        for ((id, key), fact) in deliveries {
            let receiver = &mut self.agents.get_mut(&id).unwrap().view;
            if receiver
                .facts
                .get(&key)
                .is_none_or(|old| fact.stronger_than(old))
            {
                receiver.facts.insert(key, fact);
                self.stats.shared += 1;
            }
        }
        Ok(())
    }
}
