//! Tighten a subset of rigid BVH leaves with the three pairs of planes
//! from their local bounds. The broad phase still uses the world AABB.
use super::{Bounds, BoxProxy, Mat4, Vec3};

#[derive(Default)]
pub(super) struct Rigid(pub Vec<(usize, BoxProxy)>);
impl Rigid {
    pub fn consider(&mut self, index: usize, rest: Bounds, world: Mat4, proxy: &mut BoxProxy) {
        let axes = [
            world.x_axis.truncate(),
            world.y_axis.truncate(),
            world.z_axis.truncate(),
        ];
        let size = rest.hi - rest.lo;
        let lengths = Vec3::from_array(axes.map(|v| v.length_squared())) * size * size;
        // Use physical shape rather than projected size. A change in view
        // must never change the number of leaves receiving a plane test.
        let long = (lengths.max_element().sqrt() * 100.).round();
        let thin = (lengths.min_element().sqrt() * 100.).round();
        if long < 90. || long < 2. * thin || !long.is_finite() {
            return;
        }
        let mut rows = [[0.; 4]; 3];
        let mut envelope = Vec3::ZERO;
        for i in 0..3 {
            // Cross the other two basis vectors to include mirrored,
            // non-uniform and sheared transforms without assuming TRS.
            let Some(n) = axes[(i + 1) % 3].cross(axes[(i + 2) % 3]).try_normalize() else {
                return;
            };
            let height = axes[i].dot(n).abs();
            if !height.is_finite() || height < 1e-8 {
                return;
            }
            // Keep paper-thin panels visible to indirect rays. Bound padding
            // in world space even for a nearly singular sheared transform.
            let base = 0.5 * size[i] * height;
            let half = base + (0.015 - base).max(0.).min(0.05 * height / axes[i].length());
            envelope += axes[i].abs() * (half / height);
            rows[i] = n.extend(half).to_array();
        }
        if !envelope.is_finite() {
            return;
        }
        // The broad phase must contain the padded slab in every direction.
        let center = rest.transform(world).center();
        for i in 0..3 {
            proxy.min[i] = proxy.min[i].min(center[i] - envelope[i]);
            proxy.max[i] = proxy.max[i].max(center[i] + envelope[i]);
        }
        self.0.push((
            index,
            BoxProxy {
                min: rows[0],
                max: rows[1],
                albedo: rows[2],
            },
        ))
    }

    /// Pressure selection preserves source order. Discard removed leaves
    /// and translate surviving source indices into their final slots.
    pub fn retain(&mut self, kept: &[(usize, f32)]) {
        let mut next = 0;
        self.0.retain_mut(|(src, _)| {
            while next < kept.len() && kept[next].0 < *src {
                next += 1
            }
            if next == kept.len() || kept[next].0 != *src {
                return false;
            }
            *src = next;
            true
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::visual::{Quat, vec3};
    #[test]
    fn all_corners_and_centres_stay_inside_rotated_sheared_or_mirrored_bounds() {
        for axis in 0..3 {
            let rest = Bounds {
                lo: vec3(-0.7, -2.4, 0.),
                hi: vec3(0.3, -1.4, 1.),
            };
            for turn in [0., 0.30, 0.77, 1.63, 2.46, 3.14] {
                let mut size = Vec3::splat(0.18);
                size[axis] = -12.;
                let mut world = Mat4::from_scale_rotation_translation(
                    size,
                    Quat::from_axis_angle(vec3(1., 2., 3.).normalize(), turn),
                    vec3(-3., 4., 0.5),
                );
                world.z_axis += world.y_axis.normalize() * 0.012;
                let center = rest.transform(world).center();
                let mut rigid = Rigid::default();
                rigid.consider(0, rest, world, &mut BoxProxy::default());
                assert_eq!(rigid.0.len(), 1);
                let (_index, p) = rigid.0[0];
                for mask in 0..8 {
                    let mut x = rest.lo;
                    for i in 0..3 {
                        if mask & (1 << i) != 0 {
                            x[i] = rest.hi[i];
                        }
                    }
                    let delta = world.transform_point3(x) - center;
                    for plane in [p.min, p.max, p.albedo] {
                        let n = Vec3::from_slice(&plane);
                        assert!((n.length() - 1.).abs() < 0.0001);
                        assert!((delta.dot(n).abs() - plane[3]).abs() < 0.00001);
                    }
                }
            }
        }
    }
    #[test]
    fn tilted_card_keeps_its_thickness_in_broad_phase() {
        let pane = Bounds {
            lo: vec3(-2., 0., -1.),
            hi: vec3(2., 0., 1.),
        };
        let m = Mat4::from_rotation_z(0.61);
        let mut proxy = BoxProxy::default();
        let mut rigid = Rigid::default();
        rigid.consider(1, pane, m, &mut proxy);
        assert_eq!(rigid.0[0].1.max[3], 0.015);
        for x in [-2., 2.] {
            for y in [-0.015, 0.015] {
                for z in [-1., 1.] {
                    let p = m.transform_point3(vec3(x, y, z));
                    for i in 0..3 {
                        assert!(p[i] >= proxy.min[i] - 0.00001 && p[i] <= proxy.max[i] + 0.00001);
                    }
                }
            }
        }
    }
    #[test]
    fn selected_planes_survive_stable_pressure_selection_with_correct_indices() {
        let mut set = Rigid::default();
        let b = Bounds {
            lo: Vec3::ZERO,
            hi: Vec3::ONE,
        };
        for i in 0..10 {
            set.consider(
                i,
                b,
                Mat4::from_scale(vec3(1. + i as f32, 1., 1.)),
                &mut BoxProxy::default(),
            );
        }
        set.retain(&[(0, 0.), (2, 0.), (3, 0.), (8, 0.)]);
        let got = set
            .0
            .iter()
            .map(|(idx, shape)| (*idx, shape.min[3]))
            .collect::<Vec<_>>();
        assert_eq!(got, vec![(1, 1.5), (2, 2.), (3, 4.5)]);
    }
}
