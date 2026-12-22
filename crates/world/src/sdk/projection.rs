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
    /// None selects the entire ordinary receiving set. An explicit [] selects no IDs.
    #[serde(
        default,
        deserialize_with = "actor_ids",
        skip_serializing_if = "Option::is_none"
    )]
    pub ids: Option<Set<String>>,
}

fn actor_ids<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Set<String>>, D::Error> {
    use serde::de::Error;
    let values = Vec::<String>::deserialize(d)?;
    if values.len() > 512 {
        return Err(D::Error::custom("actorView.ids permits at most 512 IDs"));
    }
    let mut ids = Set::new();
    for id in values {
        if !valid_id(&id) || !ids.insert(id) {
            return Err(D::Error::custom(
                "actorView.ids requires distinct valid actor IDs",
            ));
        }
    }
    Ok(Some(ids))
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
            if spec
                .ids
                .as_ref()
                .is_some_and(|ids| ids.len() > 512 || ids.iter().any(|id| !valid_id(id)))
            {
                return Err("actorView.ids permits at most 512 valid actor IDs".into());
            }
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
                        | "roughness"
                        | "metallic"
                        | "wetness"
                        | "wetnessDirect"
                        | "layerBlend"
                        | "layerBlendOffset"
                        | "materials"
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
                        | "frame"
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
            || matches!(self, Self::Fields(p) if p.ids.as_ref().is_some_and(Set::is_empty))
    }

    pub(crate) fn filters_actors(&self) -> bool {
        matches!(self, Self::Mode(ViewMode::None))
            || matches!(self, Self::Fields(p) if p.ids.is_some())
    }

    pub(crate) fn includes(&self, id: &str) -> bool {
        match self {
            Self::Mode(m) => matches!(m, ViewMode::Handles),
            Self::Fields(p) => p.ids.as_ref().is_none_or(|ids| ids.contains(id)),
        }
    }

    pub fn readable(&self) -> Value {
        match self {
            Self::Fields(spec) => json!(spec.components),
            _ => json!([]),
        }
    }

    pub(crate) fn readable_set(&self) -> Set<String> {
        match self {
            Self::Fields(spec) => spec.components.clone(),
            _ => Set::new(),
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
                                | "roughness"
                                | "metallic"
                                | "wetness"
                                | "wetnessDirect"
                                | "layerBlend"
                                | "layerBlendOffset"
                                | "materials"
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
                    "roughness" => {
                        if let Some(v) = pose.roughness {
                            value[field] = json!(v);
                        }
                        continue;
                    }
                    "metallic" => {
                        if let Some(v) = pose.metallic {
                            value[field] = json!(v);
                        }
                        continue;
                    }
                    "wetness" => {
                        if let Some(v) = pose.wetness {
                            value[field] = json!(v);
                        }
                        continue;
                    }
                    "wetnessDirect" => {
                        if let Some(v) = pose.wetness_direct {
                            value[field] = json!(v);
                        }
                        continue;
                    }
                    "layerBlend" => {
                        if let Some(v) = pose.layer_blend {
                            value[field] = json!(v);
                        }
                        continue;
                    }
                    "layerBlendOffset" => {
                        if let Some(v) = pose.layer_blend_offset {
                            value[field] = json!(v);
                        }
                        continue;
                    }
                    "materials" => {
                        if !pose.materials.is_empty() {
                            value[field] = json!(pose.materials);
                        }
                        continue;
                    }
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
    /// Behavior dispatch also needs the frozen snapshot when any module is present.
    pub(crate) fn root_only_view(&self) -> Option<&ActorView> {
        self.config
            .actor_view
            .as_ref()
            .filter(|_| self.config.behaviors.is_empty())
    }
}
