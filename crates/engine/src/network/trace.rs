use super::*;

#[derive(Default)]
pub(super) struct Trace {
    pub tick: u32,
    pub cursor: u64,
    pub entries: VecDeque<Value>,
    pub divergences: Vec<Value>,
}
impl Trace {
    pub fn note(&mut self, kind: &str, peer: &str, mut v: Value) {
        self.cursor += 1;
        v["cursor"] = json!(self.cursor);
        v["kind"] = json!(kind);
        v["client"] = json!(peer);
        v["observedTick"] = json!(self.tick);
        if v.get("tick").is_none() {
            v["tick"] = json!(self.tick);
        }
        self.entries.push_back(v);
        if self.entries.len() > 8192 {
            self.entries.pop_front();
        }
    }
    pub fn history(&self, key: &str, a: &Value) -> Result<Value> {
        let from = a.int("from", 0)?;
        let to = a.int("to", u32::MAX)?;
        ensure!(from <= to, "network history starts after it ends");
        let kind = a.opt("kind");
        let peer = a.opt("client");
        let list = self
            .entries
            .iter()
            .filter(|v| {
                kind.is_none_or(|k| v["kind"] == k)
                    && peer.is_none_or(|k| v["client"] == k)
                    && v["tick"]
                        .as_u64()
                        .is_some_and(|t| t >= u64::from(from) && t < u64::from(to))
            })
            .cloned()
            .collect();
        let bind = format!(
            "{}-{}",
            key,
            &world::fingerprint(&(from, to, kind, peer))[..10]
        );
        let mut out = error::page(list, &bind, a)?;
        out["oldest"] = self
            .entries
            .front()
            .map(|v| v["cursor"].clone())
            .unwrap_or_default();
        out["discarded"] = json!(self.cursor - self.entries.len() as u64);
        out["latest"] = json!(self.cursor);
        Ok(out)
    }
    pub fn mismatch(
        &mut self,
        client: &str,
        expected: &State,
        actual: &State,
        injected: bool,
    ) -> Result<()> {
        let mut found = first_difference(expected, actual)
            .context("different digests without a differing field")?;
        found["client"] = json!(client);
        found["serverDigest"] = json!(expected.digest());
        found["clientDigest"] = json!(actual.digest());
        found["injected"] = json!(injected);
        found["tick"] = json!(expected.tick);
        found["stage"] = json!("committedBeforeRepair");
        self.note("divergence", client, found.clone());
        if self.divergences.len() < 512 {
            self.divergences.push(found);
        }
        Ok(())
    }
    pub fn find(&self, a: &Value) -> Result<Value> {
        let from = a.int("from", 0)?;
        let to = a.int("to", u32::MAX)?;
        let matches = self
            .divergences
            .iter()
            .filter(|v| {
                a.opt("client").is_none_or(|c| v["client"] == c)
                    && v["tick"]
                        .as_u64()
                        .is_some_and(|t| t >= u64::from(from) && t < u64::from(to))
            })
            .collect::<Vec<_>>();
        let first = matches.iter().min_by_key(|v| v["tick"].as_u64());
        Ok(
            json!({"first":first,"mismatches":matches.len(),"stage":"committedBeforeRepair","truncated":self.divergences.len()==512}),
        )
    }
}

fn first_difference(expected: &State, actual: &State) -> Option<Value> {
    let left = serde_json::to_value(expected).ok()?;
    let right = serde_json::to_value(actual).ok()?;
    let mut field = location::first(&left, &right)?;
    let path = field["path"].as_str()?;
    // A key that is absent and an explicit null have different presence bits.
    let expected = error::small(left.pointer(path).unwrap_or(&Value::Null));
    let actual = error::small(right.pointer(path).unwrap_or(&Value::Null));
    field["expected"] = expected;
    field["actual"] = actual;
    Some(field)
}

// Diagnostic intervention is limited to a finite transform offset in a
// private replica. Detection uses an independent structural state comparison.
#[derive(Clone)]
pub(super) struct Fault {
    pub tick: u32,
    pub entity: String,
    pub axis: usize,
    pub amount: f32,
}
impl Fault {
    pub fn new(a: &Value, state: &State) -> Result<Self> {
        let tick = a.int("tick", state.tick + 1)?;
        ensure!(
            tick > state.tick && tick <= state.limit,
            "inject only at a future committed tick"
        );
        let entity = error::id(a.text("entity")?)?.to_owned();
        let axis = match a.text("field")? {
            "translation.x" => 0,
            "translation.y" => 1,
            "translation.z" => 2,
            _ => bail!("diagnostic offsets target translation.x, translation.y or translation.z"),
        };
        let amount = a["add"]
            .as_f64()
            .context("numeric offset in metres required")? as f32;
        ensure!(
            amount.abs() >= 0.001 && amount.abs() <= 100.,
            "diagnostic offset must be 0.001 to 100 metres in magnitude"
        );
        let out = Self {
            tick,
            entity,
            axis,
            amount,
        };
        out.apply(&mut state.clone())?;
        Ok(out)
    }
    pub fn apply(&self, state: &mut State) -> Result<()> {
        if let Some(play) = state.play.as_mut() {
            let p = play
                .poses
                .get_mut(&self.entity)
                .context("missing diagnostic actor")?;
            p.translation[self.axis] += self.amount;
        } else if let Some(g) = state.groups.iter_mut().find(|g| g.id == self.entity) {
            ensure!(self.axis != 1, "armies move in XZ");
            ensure!(
                self.amount.abs() >= 0.01,
                "formation offsets require at least one centimetre"
            );
            let value = if self.axis == 0 {
                &mut g.center.0
            } else {
                &mut g.center.1
            };
            *value += (self.amount * 100.).round() as i32;
        } else {
            bail!("choose a replicated actor or formation")
        }
        Ok(())
    }
}
