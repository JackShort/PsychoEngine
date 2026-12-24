use super::*;

#[derive(Default, Clone, Debug, Serialize, Deserialize, PartialEq)]
pub(super) struct Choice {
    draws: u32,
    previous: String,
}

impl Condition {
    fn validate(&self, plan: &EventBank) -> Result<()> {
        let p = plan
            .parameters
            .get(&self.parameter)
            .ok_or_else(|| format!("unknown parameter {}", self.parameter))?;
        let hi = self.max.unwrap_or(p.max);
        let lo = self.min.unwrap_or(p.min);
        if !p.accepts(hi) || !p.accepts(lo) || lo > hi || self.min.is_none() && self.max.is_none() {
            return Err(format!("invalid range on {}", self.parameter));
        }
        Ok(())
    }
    fn matches(&self, state: &SoundTimeline, plan: &EventBank, sample: u64) -> bool {
        let v = state.value(plan, &self.parameter, sample);
        self.min.is_none_or(|m| m <= v) && self.max.is_none_or(|m| v <= m)
    }
}
impl Layer {
    pub(super) fn validate(&self, audio: &Value, plan: &EventBank) -> Result<()> {
        if !(1..=256).contains(&self.variants.len()) || self.after_samples as u64 > WINDOW {
            return Err("expected 1..256 variants and delay of at most 30 seconds".into());
        }
        if let Some(c) = &self.when {
            c.validate(plan)?
        }
        for v in &self.variants {
            let id = &v.cue;
            if !valid_id(id)
                || plan.continuous.contains(id)
                || (audio["graphs"][id].is_null() && audio["cues"][id].is_null())
            {
                return Err(format!("expected a declared finite graph or cue, got {id}"));
            }
            if !(1..=1_000_000).contains(&v.weight)
                || v.priority.is_some_and(|p| p > 5)
                || v.gain_spread < 0.
                || v.pitch_spread < 0.
                || !(0.0..=3.0).contains(&(v.gain - v.gain_spread))
                || !(0.0..=3.0).contains(&(v.gain + v.gain_spread))
                || !(0.22..=4.0).contains(&(v.pitch - v.pitch_spread))
                || !(0.22..=4.0).contains(&(v.pitch + v.pitch_spread))
            {
                return Err(format!(
                    "invalid weight, priority, pitch or gain range on {id}"
                ));
            }
            if let Some(c) = &v.when {
                c.validate(plan)?
            }
        }
        Ok(())
    }
}
impl SoundTimeline {
    pub(super) fn select(
        &mut self,
        plan: &EventBank,
        call: EventCall,
        index: usize,
        seed: u32,
        sample: u64,
    ) -> Result<Option<Value>> {
        let layer = plan
            .events
            .get(&call.event)
            .and_then(|e| e.layers.get(index))
            .ok_or_else(|| format!("missing scheduled layer {}[{index}]", call.event))?;
        let matches =
            |when: &Option<Condition>| when.as_ref().is_none_or(|p| p.matches(self, plan, sample));
        if !matches(&layer.when) {
            return Ok(None);
        }
        let mut available = layer
            .variants
            .iter()
            .filter(|v| matches(&v.when))
            .collect::<Vec<_>>();
        if available.is_empty() {
            return Ok(None);
        }
        // Stream position is local to a layer. Adding music elsewhere cannot
        // perturb a seeded set of footfalls. Ineligible layers consume no draw.
        let key = format!("{}:{index}", call.event);
        let choice = self.history.entry(key.clone()).or_default();
        if layer.no_repeat && available.iter().any(|v| v.cue != choice.previous) {
            available.retain(|v| v.cue != choice.previous);
        }
        let base = key.bytes().fold(seed ^ 2166136261, |h, b| {
            (h ^ u32::from(b)).wrapping_mul(16777619)
        });
        let x = crate::mix(base ^ crate::mix(choice.draws));
        choice.draws = choice.draws.wrapping_add(1);
        let sum: u32 = available.iter().map(|v| v.weight).sum();
        let mut pick = ((x as u64 * sum as u64) >> 32) as u32;
        let v = available
            .into_iter()
            .find(|v| {
                if pick < v.weight {
                    return true;
                }
                pick -= v.weight;
                false
            })
            .ok_or("invalid sound weights")?;
        choice.previous = v.cue.clone();
        let signed = |salt| ((crate::mix(x ^ salt) >> 8) as f32 / 8_388_608.) - 1.;
        let gain = (call.gain * (v.gain + v.gain_spread * signed(0x1678efe1))).clamp(0., 3.);
        let pitch = (call.pitch * (v.pitch + v.pitch_spread * signed(0x6b5a3a18))).clamp(0.22, 4.);
        let mut data = json!({"cue":v.cue,"pitch":pitch,"gain":gain,"at":call.at,"range":call.range,
            "priority":call.priority.or(v.priority),"bus":call.bus.or(v.bus)});
        data.as_object_mut().unwrap().retain(|_, v| !v.is_null());
        if let Some(id) = call.id {
            data["id"] = json!(format!("{id}/{index}"))
        }
        Ok(Some(data))
    }
}
