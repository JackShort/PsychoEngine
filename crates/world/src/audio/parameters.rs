//! The event host and the sample clock share these declarations.
use super::*;

pub const MAX_PARAMETERS: usize = usize::MAX / 2;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Parameter {
    pub default: f32,
    pub min: f32,
    pub max: f32,
    #[serde(default)]
    pub smooth_ms: f32,
}

impl Parameter {
    pub fn accepts(&self, value: f32) -> bool {
        value.is_finite() && (self.min..=self.max).contains(&value)
    }

    pub fn validate(&self) -> Result<()> {
        if !self.accepts(self.default)
            || !(self.max - self.min).is_finite()
            || !(0.0..=10_000.).contains(&self.smooth_ms)
        {
            return Err("expected finite min <= default <= max and smoothMs in 0..10000".into());
        }
        Ok(())
    }
}

pub fn parameters(audio: &Value) -> Result<BTreeMap<String, Parameter>> {
    let mut out = BTreeMap::new();
    let Some(raw) = audio.get("parameters") else {
        return Ok(out);
    };
    let entries = raw
        .as_object()
        .ok_or("audio.parameters must be a named object")?;
    if entries.len() > MAX_PARAMETERS {
        return Err(format!(
            "audio.parameters exceeds {MAX_PARAMETERS} declarations"
        ));
    }
    for (name, spec) in entries {
        if !valid_id(name) {
            return Err(format!("invalid audio parameter ID {name}"));
        }
        let p: Parameter = serde_json::from_value(spec.clone())
            .map_err(|e| format!("audio.parameters.{name}: {e}"))?;
        p.validate()
            .map_err(|e| format!("audio.parameters.{name}: {e}"))?;
        out.insert(name.clone(), p);
    }
    Ok(out)
}
