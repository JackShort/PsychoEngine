//! Read-only requests are batched against the same completed tick observed
//! by scripts. Changes to a vessel on this tick cannot alter another script's
//! sensor within the batch.
use super::*;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum Request {
    Water { point: [f32; 3] },
}

pub fn validate_point(point: [f32; 3]) -> Result<()> {
    if point.into_iter().all(altitude) {
        Ok(())
    } else {
        Err("water point must contain finite XYZ coordinates within ±10000 m".into())
    }
}

#[derive(Default)]
pub(crate) struct Queries<'a>(Option<Field<'a>>);
impl<'a> Queries<'a> {
    pub(crate) fn field(
        &mut self,
        stage: &'a crate::Stage,
        physics: &Physics,
        tick: u32,
    ) -> (&Field<'a>, f32) {
        let seconds = tick.saturating_sub(1) as f32 / crate::HZ as f32;
        (
            self.0.get_or_insert_with(|| {
                Field::new(&stage.terrain, stage.water_y, Some(physics))
                    .with_wakes(Some(physics), seconds)
            }),
            seconds,
        )
    }
    pub(crate) fn sample(
        &mut self,
        stage: &'a crate::Stage,
        physics: &Physics,
        tick: u32,
        query: &Value,
        provider: Option<crate::plugins::simulation::providers::Water<'_>>,
        native: Option<&dyn crate::plugin::services::WaterField>,
    ) -> Result<Value> {
        let Request::Water { point } =
            crate::parse_json_value(query).map_err(|e| format!("water request: {e}"))?;
        validate_point(point)?;
        let (field, seconds) = self.field(stage, physics, tick);
        serde_json::to_value(field.sample_with_native(point, seconds, provider, native)?)
            .map_err(|e| e.to_string())
    }
}
