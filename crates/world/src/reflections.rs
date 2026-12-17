//! Level-local glossy capture volumes. Units are world metres. The host can
//! predict the projection without executing or reading any renderer state.
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const MAX_PROBES: usize = 4;
pub const fn resolution(compact: bool) -> u32 {
    if compact { 8 } else { 18 }
}
fn unity() -> f32 {
    1.
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ReflectionProbe {
    pub id: String,
    pub center: [f32; 3],
    pub half_extents: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade: Option<f32>,
    #[serde(default = "unity")]
    pub strength: f32,
}
impl ReflectionProbe {
    pub fn origin(&self) -> Vec3 {
        self.capture.unwrap_or(self.center).into()
    }
    pub fn feather(&self) -> f32 {
        self.fade
            .unwrap_or_else(|| Vec3::from(self.half_extents).min_element().min(0.5))
    }
    pub fn influence(&self, position: Vec3) -> f32 {
        let local = position - Vec3::from(self.center);
        let wall = (Vec3::from(self.half_extents) - local.abs()).min_element();
        let u = (wall / self.feather()).clamp(0., 1.);
        self.strength * u * u * (3. - 2. * u)
    }
    /// Input is inside this volume. Parallel axes have no outgoing wall.
    pub fn project(&self, position: Vec3, direction: Vec3) -> Vec3 {
        let local = position - Vec3::from(self.center);
        let extent = Vec3::from(self.half_extents);
        let mut distance = f32::INFINITY;
        for i in 0..3 {
            let step = direction[i];
            if step.abs() > 1e-7 {
                distance = distance.min((extent[i] - step.signum() * local[i]) / step.abs());
            }
        }
        (position + direction * distance - self.origin()).normalize_or_zero()
    }
}

pub fn validate(probes: &[ReflectionProbe]) -> Result<(), String> {
    if probes.len() > MAX_PROBES {
        return Err(format!(
            "Supply at most {MAX_PROBES} reflection probes per level"
        ));
    }
    let mut ids = BTreeSet::new();
    for p in probes {
        if !crate::valid_id(&p.id) || !ids.insert(&p.id) {
            return Err("Reflection probe ids must be valid and unique".into());
        }
        let extent = Vec3::from(p.half_extents);
        if !p.center.into_iter().all(|n| n.abs() <= 10000.)
            || !p
                .half_extents
                .into_iter()
                .all(|n| (0.05..=500.).contains(&n))
        {
            return Err(format!(
                "{} needs a finite center within 10000 m of the origin on each axis, and halfExtents in 0.05..500 m",
                p.id
            ));
        }
        let offset = (p.origin() - Vec3::from(p.center)).abs();
        if !offset.is_finite() || !(offset + Vec3::splat(0.005)).cmplt(extent).all() {
            return Err(format!("{} capture must be over 5 mm inside the box", p.id));
        }
        if !(0.001..=extent.min_element()).contains(&p.feather())
            || !(0.0..=1.).contains(&p.strength)
        {
            return Err(format!(
                "{} fade must fit inside halfExtents and strength must be in 0..1",
                p.id
            ));
        }
    }
    Ok(())
}

/// Returned weights include both the boundary and roughness fade. A missed
/// ray on the GPU returns its share to the distant environment.
pub fn weights(probes: &[ReflectionProbe], position: Vec3, roughness: f32) -> Vec<f32> {
    let mut values: Vec<_> = probes.iter().map(|p| p.influence(position)).collect();
    let sum = values.iter().sum::<f32>().max(1.);
    let r = ((roughness - 0.32) / 0.36).clamp(0., 1.);
    let scale = (1. - r * r * (3. - 2. * r)) / sum;
    for v in &mut values {
        *v *= scale
    }
    values
}
#[cfg(test)]
mod tests {
    use super::*;
    fn room() -> ReflectionProbe {
        serde_json::from_str(r#"{"id":"hall","center":[1,3,0],"halfExtents":[2,4,6]}"#).unwrap()
    }
    #[test]
    fn reject_bad_captures() {
        let mut a = room();
        assert!(validate(&[a.clone()]).is_ok());
        assert!(validate(&[a.clone(), a.clone()]).is_err());
        a.capture = Some([3., 3., 0.]);
        assert!(validate(&[a.clone()]).is_err());
        a.capture = Some([1., 3., f32::NAN]);
        assert!(validate(&[a.clone()]).is_err());
        a.capture = None;
        a.half_extents[1] = -2.;
        assert!(validate(&[a]).is_err())
    }
    #[test]
    fn box_projection_at_center_parallel_and_offset() {
        let mut a = room();
        let center = Vec3::from(a.center);
        assert_eq!(a.project(center, Vec3::Y), Vec3::Y);
        a.capture = Some([0., 3., 1.]);
        let d = a.project(center, Vec3::NEG_Z);
        assert!(d.distance(Vec3::new(1., 0., -7.).normalize()) < 1e-6);
        assert!(
            a.project(center + Vec3::X, Vec3::Y)
                .distance(Vec3::new(2., 4., -1.).normalize())
                < 1e-6
        )
    }
    #[test]
    fn overlap_fades_smoothly_to_background() {
        let a = room();
        let c = Vec3::from(a.center);
        let mut b = room();
        b.id = "box2".into();
        b.strength = 0.25;
        let p = [a, b];
        assert_eq!(weights(&p, c, 0.), vec![0.8, 0.2]);
        assert_eq!(weights(&p, c, 0.8), vec![0., 0.]);
        assert_eq!(weights(&p, c + Vec3::X * 1.75, 0.), vec![0.5, 0.125]);
        assert_eq!(weights(&p, c - Vec3::X * 2., 0.), vec![0., 0.]);
    }
}
