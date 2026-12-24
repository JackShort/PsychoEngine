//! Blend trees. A state can play several clips at once, weighted by one or
//! two float parameters. Children stay in phase: each plays the same share
//! of its own length, so feet land together whatever the mix.
use super::*;

pub const MAX_BLENDS: usize = 512;
pub const MAX_CHILDREN: usize = 128;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Child<T> {
    pub clip: String,
    /// Parameter value at which this clip plays alone.
    pub at: T,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum BlendTree {
    /// Children in ascending order of `at`. Values outside the range clamp.
    #[serde(rename = "1d")]
    Linear {
        parameter: String,
        children: Vec<Child<f32>>,
        #[serde(default, skip_serializing_if = "EventMode::is_default")]
        events: EventMode,
    },
    /// Freely placed children, for example strafing by local X and Z speed.
    #[serde(rename = "2d")]
    Planar {
        parameters: [String; 2],
        children: Vec<Child<[f32; 2]>>,
        #[serde(default, skip_serializing_if = "EventMode::is_default")]
        events: EventMode,
    },
}

fn float(params: &BTreeMap<String, Param>, key: &str) -> f32 {
    match params.get(key) {
        Some(&Param::Number(x)) => x,
        _ => 0.,
    }
}

impl BlendTree {
    pub fn events(&self) -> EventMode {
        match self {
            Self::Linear { events, .. } | Self::Planar { events, .. } => *events,
        }
    }
    pub fn clips(&self) -> Vec<&str> {
        match self {
            Self::Linear { children, .. } => children.iter().map(|c| c.clip.as_str()).collect(),
            Self::Planar { children, .. } => children.iter().map(|c| c.clip.as_str()).collect(),
        }
    }

    pub fn validate(&self, parameters: &BTreeMap<String, Parameter>) -> Result<()> {
        let names: Vec<&String> = match self {
            Self::Linear { parameter, .. } => vec![parameter],
            Self::Planar { parameters, .. } => parameters.iter().collect(),
        };
        for name in names {
            if !matches!(parameters.get(name), Some(Parameter::Float { .. })) {
                return Err(format!("{name} must be a float parameter"));
            }
        }
        let clips = self.clips();
        if clips.is_empty() || clips.len() > MAX_CHILDREN || clips.iter().any(|c| !clip_name(c)) {
            return Err(format!(
                "expected 1 to {MAX_CHILDREN} children with clip names of 1 to {MAX_CLIP_NAME} bytes"
            ));
        }
        match self {
            Self::Linear { children, .. } => {
                if children.iter().any(|c| !number(c.at))
                    || children.windows(2).any(|pair| pair[0].at >= pair[1].at)
                {
                    return Err("children need finite `at` values in ascending order".into());
                }
            }
            Self::Planar { children, .. } => {
                let near = |a: [f32; 2], b: [f32; 2]| {
                    let (x, y) = (a[0] - b[0], a[1] - b[1]);
                    x * x + y * y < 1e-10
                };
                if children.iter().any(|c| !c.at.iter().all(|v| number(*v)))
                    || children
                        .iter()
                        .enumerate()
                        .any(|(i, a)| children[..i].iter().any(|b| near(a.at, b.at)))
                {
                    return Err("children need finite, distinct `at` positions".into());
                }
            }
        }
        Ok(())
    }

    /// One share per child, in order. Shares are within 0..1 and sum to one.
    /// Uses only add, multiply, divide and compare.
    pub fn weights(&self, params: &BTreeMap<String, Param>, out: &mut Vec<f32>) {
        out.clear();
        match self {
            Self::Linear {
                parameter,
                children,
                ..
            } => {
                out.resize(children.len(), 0.);
                let last = children.len() - 1;
                let x = float(params, parameter).clamp(children[0].at, children[last].at);
                // The last interval whose start is at or below the value.
                let i = children[..last].iter().rposition(|c| c.at <= x).unwrap_or(0);
                if last == 0 {
                    out[0] = 1.;
                } else {
                    let (a, b) = (children[i].at, children[i + 1].at);
                    let t = ((x - a) / (b - a)).clamp(0., 1.);
                    out[i] = 1. - t;
                    out[i + 1] = t;
                }
            }
            Self::Planar {
                parameters,
                children,
                ..
            } => {
                // Gradient bands: a child's share falls off linearly toward
                // every other child and the smallest such share wins. Each
                // child plays alone at its own position, and the result is
                // continuous everywhere for any placement.
                let p = [float(params, &parameters[0]), float(params, &parameters[1])];
                let mut sum = 0.;
                for (i, a) in children.iter().enumerate() {
                    let mut share = 1f32;
                    for (j, b) in children.iter().enumerate() {
                        if i == j {
                            continue;
                        }
                        let d = [b.at[0] - a.at[0], b.at[1] - a.at[1]];
                        let along = (p[0] - a.at[0]) * d[0] + (p[1] - a.at[1]) * d[1];
                        let h = 1. - along / (d[0] * d[0] + d[1] * d[1]);
                        share = share.min(h.clamp(0., 1.));
                    }
                    out.push(share);
                    sum += share;
                }
                if sum > 0. {
                    for w in out.iter_mut() {
                        *w /= sum;
                    }
                } else {
                    out[0] = 1.;
                }
            }
        }
    }
}
