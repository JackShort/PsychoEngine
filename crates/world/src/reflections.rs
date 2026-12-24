//! Level-local glossy capture volumes. Units are world metres. The host can
//! predict the projection without executing or reading any renderer state.
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Maximum simultaneous active GPU reflection probes in the hardware cubemap array
/// (2048 array layers / 6 faces = 341, matching UE5).
/// Scenes may place any number of probes; the renderer selects the nearest active set
/// bounded by `min(MAX_PROBES, device.limits().max_texture_array_layers / 6)`.
pub const MAX_PROBES: usize = 341;
pub const fn resolution(compact: bool) -> u32 {
    if compact { 8 } else { 18 }
}
/// Tier-aware reflection cubemap face width: preserves 8 px (Mobile/Compact) and
/// 18 px (Standard) while unlocking 64 px desktop cubemaps on High/Ultra tiers.
pub const fn resolution_for_tier(tier: crate::RenderTier) -> u32 {
    match tier {
        crate::RenderTier::Mobile | crate::RenderTier::Compact => 8,
        crate::RenderTier::Standard => 18,
        crate::RenderTier::High | crate::RenderTier::Ultra => 64,
    }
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
    let mut ids = BTreeSet::new();
    for p in probes {
        if !crate::valid_id(&p.id) || !ids.insert(&p.id) {
            return Err("Reflection probe ids must be valid and unique".into());
        }
        let extent = Vec3::from(p.half_extents);
        if !p.center.into_iter().all(f32::is_finite)
            || !p
                .half_extents
                .into_iter()
                .all(|n| n.is_finite() && n >= 0.05)
        {
            return Err(format!(
                "{} needs a finite center and halfExtents >= 0.05 m",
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

/// Select up to `limit` highest-priority reflection probes for the given `focus` point.
/// Probes containing `focus` rank first (by highest influence, then smallest box volume
/// so inner rooms beat outer halls), followed by nearest AABB distance. Returned indices
/// are sorted in scene order so slot order stays deterministic.
pub fn select_nearest(probes: &[ReflectionProbe], focus: Vec3, limit: usize) -> Vec<usize> {
    if limit == 0 || probes.is_empty() {
        return Vec::new();
    }
    if probes.len() <= limit {
        return (0..probes.len()).collect();
    }
    let mut ranked: Vec<(usize, f32, f32, f32)> = probes
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let extent = Vec3::from(p.half_extents);
            let outside = ((focus - Vec3::from(p.center)).abs() - extent).max(Vec3::ZERO);
            let dist2 = outside.length_squared();
            let influence = if dist2 == 0. { p.influence(focus) } else { 0. };
            let volume = extent.x * extent.y * extent.z;
            (i, dist2, influence, volume)
        })
        .collect();
    let cmp = |a: &(usize, f32, f32, f32), b: &(usize, f32, f32, f32)| {
        a.1.total_cmp(&b.1)
            .then_with(|| b.2.total_cmp(&a.2))
            .then_with(|| a.3.total_cmp(&b.3))
            .then_with(|| a.0.cmp(&b.0))
    };
    ranked.select_nth_unstable_by(limit, cmp);
    ranked.truncate(limit);
    let mut out: Vec<usize> = ranked.into_iter().map(|r| r.0).collect();
    out.sort_unstable();
    out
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
    #[test]
    fn select_nearest_prioritizes_containing_and_closest_probes() {
        assert_eq!(MAX_PROBES, 341);
        assert_eq!(resolution(true), 8);
        assert_eq!(resolution(false), 18);
        assert_eq!(resolution_for_tier(crate::RenderTier::Compact), 8);
        assert_eq!(resolution_for_tier(crate::RenderTier::Standard), 18);
        assert_eq!(resolution_for_tier(crate::RenderTier::High), 64);
        assert_eq!(resolution_for_tier(crate::RenderTier::Ultra), 64);
        let mut probes = Vec::new();
        for i in 0..360 {
            probes.push(ReflectionProbe {
                id: format!("p{i}"),
                center: [i as f32 * 20., 2., 0.],
                half_extents: [6., 4., 6.],
                capture: None,
                fade: None,
                strength: 1.,
            });
        }
        // Add a large outer hall and a smaller inner room both enclosing x = 7000.
        probes[350].half_extents = [30., 10., 30.];
        probes[351].center = [7000., 2., 0.];
        probes[351].half_extents = [3., 3., 3.];
        // Focus at x = 7000 should pick the 341 closest probes (upper range), including both 350 & 351,
        // while culling the distant probes near x = 0.
        let active = select_nearest(&probes, Vec3::new(7000., 2., 0.), MAX_PROBES);
        assert_eq!(active.len(), MAX_PROBES);
        assert!(active.windows(2).all(|w| w[0] < w[1]), "active slots must stay in scene order");
        assert!(active.contains(&350) && active.contains(&351));
        assert!(!active.contains(&0));
        // With a tight limit of 1, the smaller inner room probe (351) beats the outer hall (350).
        assert_eq!(select_nearest(&probes, Vec3::new(7000., 2., 0.), 1), vec![351]);
    }
}
