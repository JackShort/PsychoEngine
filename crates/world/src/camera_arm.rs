//! Only the authored request belongs in the simulation. Contact and smoothing
//! are resolved in the spatial player and never feed simulation state.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct CameraArm {
    pub radius: f32,
    pub padding: f32,
    pub minimum: f32,
    pub return_half_life: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub look_ahead: Option<f32>,
    pub margin: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_fov: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignore: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub subjects: Vec<[f32; 4]>,
}

impl Default for CameraArm {
    fn default() -> Self {
        Self {
            radius: 0.45,
            padding: 0.2,
            minimum: 1.,
            return_half_life: 0.25,
            look_ahead: None,
            margin: 0.08,
            max_fov: None,
            ignore: None,
            subjects: vec![],
        }
    }
}

impl CameraArm {
    pub fn validate(&self) -> Result<(), String> {
        for (name, value, min, max) in [
            ("radius", self.radius, 0.02, 2.),
            ("padding", self.padding, 0., 2.),
            ("minimum", self.minimum, 0.1, 100.),
            ("returnHalfLife", self.return_half_life, 0.01, 10.),
            ("lookAhead", self.look_ahead.unwrap_or_default(), 0., 0.3),
            ("margin", self.margin, 0., 0.45),
            ("maxFov", self.max_fov.unwrap_or(155.), 5., 155.),
        ] {
            if !(min..=max).contains(&value) {
                return Err(format!("camera.arm.{name} requires {min}..{max}"));
            }
        }
        if self
            .ignore
            .as_deref()
            .is_some_and(|id| !crate::valid_id(id))
        {
            return Err("camera.arm.ignore requires an entity ID".into());
        }
        if self.subjects.len() > 8
            || self.subjects.iter().any(|s| {
                !s[..3].iter().all(|p| (-100_000.0..=100_000.).contains(p))
                    || !(0.0..=100.).contains(&s[3])
            })
        {
            return Err("camera.arm.subjects requires up to 8 [x,y,z,radius] spheres within ±100000 m and radius 0..100 m".into());
        }
        Ok(())
    }

    pub(super) fn interpolate_subjects(&mut self, old: &Self, alpha: f32) {
        if self.ignore == old.ignore && self.subjects.len() == old.subjects.len() {
            for (current, previous) in self.subjects.iter_mut().zip(&old.subjects) {
                for (v, &a) in current.iter_mut().zip(previous) {
                    *v = a + (*v - a) * alpha;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::Lens;
    use serde_json::{Value, json};

    fn request() -> Value {
        json!({"eye":[0.,1.,3.],"target":[0.,1.,0.],"fov":48.0,"roll":0.0,"cut":false,"focus":0.0})
    }

    #[test]
    fn camera_arm_legacy_lens_and_disabled_widening() {
        let raw = request();
        let lens: Lens = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(serde_json::to_value(lens).unwrap(), raw);
        let mut value = request();
        value["arm"] = json!({});
        let lens: Lens = serde_json::from_value(value).unwrap();
        lens.validate().unwrap();
        assert!(
            serde_json::to_value(&lens).unwrap()["arm"]
                .get("lookAhead")
                .is_none()
        );
        assert_eq!(lens.arm.unwrap().max_fov, None);
    }

    #[test]
    fn camera_arm_rejects_invalid_requests() {
        for arm in [
            json!({"speed":2}),
            json!({"margin":0.49}),
            json!({"minimum":-1}),
            json!({"returnHalfLife":0}),
            json!({"lookAhead":0.31}),
            json!({"lookAhead":-0.01}),
            json!({"maxFov":170}),
            json!({"subjects":[[0,0,0,-1]]}),
            json!({"ignore":"@terrain"}),
            json!({"subjects": vec![[0;4];9]}),
        ] {
            let mut value = request();
            value["arm"] = arm;
            if let Ok(lens) = serde_json::from_value::<Lens>(value) {
                assert!(lens.validate().is_err());
            }
        }
    }

    #[test]
    fn camera_arm_interpolates_ordered_subjects_except_on_cuts() {
        let mut value = request();
        value["arm"] = json!({"subjects":[[1,0,0,1]]});
        let old: Lens = serde_json::from_value(value.clone()).unwrap();
        value["arm"]["subjects"] = json!([[3, 0, 0, 1.5]]);
        let mut new: Lens = serde_json::from_value(value).unwrap();
        assert_eq!(
            new.interpolated(&old, 0.5).arm.unwrap().subjects,
            [[2., 0., 0., 1.25]]
        );
        new.cut = true;
        assert_eq!(new.interpolated(&old, 0.5), new);
    }
}
