//! What a caller may ask of a path-traced picture, the same for stills and
//! film. The player reads the same fields (`Options` in its path_tracer.rs).
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Options {
    pub samples: u32,
    pub bounces: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_limit: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub noise: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clamp: Option<f64>,
    pub seed: u32,
    pub show_lamps: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub denoise: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<[f64; 2]>,
    /// Buffers for the player to keep. A caller asks for views instead, with
    /// `passes` beside `pathTrace`.
    #[serde(skip_deserializing, skip_serializing_if = "Vec::is_empty")]
    pub passes: Vec<String>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            samples: 256,
            bounces: 8,
            time_limit: None,
            noise: None,
            clamp: None,
            seed: 0,
            show_lamps: false,
            denoise: false,
            points: vec![],
            passes: vec![],
        }
    }
}
impl Options {
    /// `pathTrace` of a request: true for the defaults, or its settings.
    pub fn parse(a: &Value) -> Result<Option<Self>> {
        let options = match a.get("pathTrace") {
            None | Some(Value::Null | Value::Bool(false)) => return Ok(None),
            Some(Value::Bool(true)) => Self::default(),
            Some(v) => serde_json::from_value(v.clone()).context(
                "pathTrace is true or {samples,bounces,timeLimit,noise,clamp,seed,showLamps,denoise,points}",
            )?,
        };
        let above = |v: Option<f64>, most: f64| v.is_none_or(|v| v > 0. && v <= most);
        ensure!(
            (1..=65536).contains(&options.samples),
            "pathTrace samples must be 1 to 65536"
        );
        ensure!(options.bounces <= 64, "pathTrace bounces must be 0 to 64");
        ensure!(
            above(options.time_limit, 86400.),
            "pathTrace timeLimit must be above 0 and at most 86400 seconds"
        );
        ensure!(
            options.noise.is_none_or(|v| v > 0. && v < 1.),
            "pathTrace noise must be between 0 and 1"
        );
        ensure!(
            above(options.clamp, f64::from(f32::MAX)),
            "pathTrace clamp must be above 0"
        );
        ensure!(
            !options.denoise || options.samples >= 8,
            "pathTrace denoise needs at least 8 samples"
        );
        ensure!(
            options.points.len() <= 128
                && options.points.iter().flatten().all(|v| (0. ..=1.).contains(v)),
            "pathTrace points are at most 128 pairs from 0 to 1"
        );
        Ok(Some(options))
    }
}

/// The request field's schema, for every command that takes one.
pub fn schema(result: &mut Value) {
    result["properties"]["pathTrace"] = json!({
        "description":"Path trace the picture offline instead of using the real-time renderer. true for the defaults. The result's pathTrace.notTraced names what the scene shows that was left out. See docs/path-tracer.md.",
        "anyOf":[{"type":"boolean"},settings()]
    });
}
/// The settings by themselves.
pub fn settings() -> Value {
    let limits = Options::default();
    json!({"type":"object","additionalProperties":false,"properties":{
            "samples":{"type":"integer","minimum":1,"maximum":65536,"default":limits.samples,"description":"Paths a pixel, at most."},
            "bounces":{"type":"integer","minimum":0,"maximum":64,"default":limits.bounces,"description":"Times light may scatter after the surface in view."},
            "timeLimit":{"type":"number","exclusiveMinimum":0,"maximum":86400,"description":"Seconds of tracing for each picture. The number of samples then depends on the machine."},
            "noise":{"type":"number","exclusiveMinimum":0,"exclusiveMaximum":1,"description":"Stop once the picture's relative noise is below this, such as 0.02."},
            "clamp":{"type":"number","exclusiveMinimum":0,"description":"The brightest that bounced light of one sample may be. It hides bright specks and loses light. Off when omitted."},
            "seed":{"type":"integer","minimum":0,"maximum":u32::MAX,"default":limits.seed},
            "showLamps":{"type":"boolean","default":limits.show_lamps,"description":"Show area lamps as the glowing shapes that they are. The real-time picture does not."},
            "denoise":{"type":"boolean","default":limits.denoise,"description":"Take out the noise that is left. It looks at one picture alone, in a film at one moment of the shutter, so it does not smear movement. It can soften fine reflections and shadows when samples are few."},
            "points":{"type":"array","maxItems":128,"items":{"type":"array","items":{"type":"number","minimum":0,"maximum":1},"minItems":2,"maxItems":2},"description":"Places in a still, 0 to 1 across and down, whose linear light before exposure the report gives as numbers, each with its standard error."}}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_read_and_checked() -> Result<()> {
        assert_eq!(Options::parse(&json!({}))?, None);
        assert_eq!(Options::parse(&json!({"pathTrace":false}))?, None);
        assert_eq!(
            Options::parse(&json!({"pathTrace":true}))?,
            Some(Options::default())
        );
        let some = Options::parse(&json!({"pathTrace":{"samples":32,"noise":0.02}}))?.unwrap();
        assert_eq!(
            (some.samples, some.noise, some.bounces),
            (32, Some(0.02), 8)
        );
        for bad in [
            json!(1),
            json!({"samples":0}),
            json!({"bounces":65}),
            json!({"timeLimit":0}),
            json!({"noise":1}),
            json!({"clamp":-1}),
            json!({"denoise":true,"samples":4}),
            json!({"points":[[0.5, 1.5]]}),
        ] {
            assert!(
                Options::parse(&json!({"pathTrace":bad})).is_err(),
                "accepted {bad}"
            );
        }
        Ok(())
    }
}
