//! The root can opt into a narrow actor snapshot. Behavior-specific views
//! continue to use their own read sets against the same committed barrier.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(untagged, try_from = "Value")]
pub enum ActorView {
    Mode(ViewMode),
    Fields(Projection),
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum ViewMode {
    None,
    Handles,
}

#[derive(Default, Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Projection {
    pub fields: Set<String>,
    pub components: Set<String>,
}

impl TryFrom<Value> for ActorView {
    type Error = String;
    fn try_from(value: Value) -> Result<Self> {
        match value {
            Value::String(_) => serde_json::from_value(value).map(Self::Mode),
            Value::Object(_) => serde_json::from_value(value).map(Self::Fields),
            _ => return Err("actorView requires none, handles or a projection object".into()),
        }
        .map_err(|e| format!("invalid actorView: {e}"))
    }
}

impl ActorView {
    pub fn validate(&self, config: &Config) -> Result<()> {
        if let Self::Fields(spec) = self {
            for key in &spec.fields {
                if !matches!(
                    key.as_str(),
                    "translation"
                        | "rotation"
                        | "scale"
                        | "visible"
                        | "clip"
                        | "seconds"
                        | "tint"
                        | "emission"
                        | "opacity"
                        | "data"
                        | "velocity"
                        | "angularVelocity"
                        | "mass"
                        | "inertia"
                        | "inertiaOrientation"
                        | "centerOfMass"
                        | "worldCenterOfMass"
                        | "autoInertia"
                        | "grounded"
                        | "enabled"
                        | "movement"
                        | "support"
                        | "sleeping"
                        | "wheels"
                        | "navigation"
                        | "light"
                        | "emitter"
                        | "animation"
                        | "clipDuration"
                        | "clipTime"
                        | "clipEnded"
                        | "markers"
                        | "rootDelta"
                ) {
                    return Err(format!("unknown SDK actorView field {key}"));
                }
            }
            for key in &spec.components {
                if !config.components.contains_key(key) && !BUILTINS.contains(&key.as_str()) {
                    return Err(format!("unknown SDK actorView component {key}"));
                }
            }
        }
        Ok(())
    }

    pub fn empty(&self) -> bool {
        matches!(self, Self::Mode(ViewMode::None))
    }

    pub fn readable(&self) -> Value {
        match self {
            Self::Fields(spec) => json!(spec.components),
            _ => json!([]),
        }
    }

    /// Avoid building physics and animation data for common pose-only reads.
    /// More involved projections reuse the complete actor extraction path.
    pub fn pose_only(&self) -> bool {
        match self {
            Self::Mode(_) => true,
            Self::Fields(spec) => {
                spec.components.is_empty()
                    && spec.fields.iter().all(|key| {
                        matches!(
                            key.as_str(),
                            "translation"
                                | "rotation"
                                | "scale"
                                | "visible"
                                | "clip"
                                | "seconds"
                                | "tint"
                                | "emission"
                                | "opacity"
                                | "data"
                        )
                    })
            }
        }
    }

    pub fn pose(&self, pose: &Presentation, spec: &Driver) -> Value {
        let mut value = json!({});
        if let Self::Fields(projection) = self {
            for field in &projection.fields {
                value[field] = match field.as_str() {
                    "translation" => json!(pose.translation),
                    "rotation" => json!(pose.rotation),
                    "scale" => json!(pose.scale),
                    "visible" => json!(pose.visible),
                    "clip" => json!(pose.clip),
                    "seconds" => json!(pose.seconds),
                    "tint" => json!(pose.tint),
                    "emission" => json!(pose.emission),
                    "opacity" => json!(pose.opacity),
                    "data" => spec.data.clone(),
                    _ => unreachable!("only called for validated pose fields"),
                }
            }
        }
        value
    }

    pub fn project(&self, actor: &Value) -> Value {
        let mut view = json!({"handle":actor["handle"],"tags":actor["tags"],
                            "layer":actor["layer"],"components":{}});
        if let Self::Fields(projection) = self {
            for field in &projection.fields {
                if let Some(value) = actor.get(field) {
                    view[field] = value.clone();
                }
            }
            for key in &projection.components {
                if let Some(value) = actor["components"].get(key) {
                    view["components"][key] = value.clone();
                }
            }
            // Spatial queries over Transform use the same shortcut as behaviors.
            if projection.components.contains("Transform") {
                view["translation"] = actor["translation"].clone();
            }
        }
        view
    }
}

impl Plan {
    pub(crate) fn pose_view(&self) -> Option<&ActorView> {
        self.config
            .actor_view
            .as_ref()
            .filter(|v| self.config.behaviors.is_empty() && v.pose_only())
    }
}
