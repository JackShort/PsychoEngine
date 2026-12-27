//! Orient transparent mesh cards once per picture, after camera interpolation.
//! Work on the renderer's copy, keeping the attachment in the simulated world.
use crate::rig::View;
use art::{Mat3, Quat, Vec3};
use world::{Billboard, Presentation};

pub(super) struct Facing {
    eye: Vec3,
    rotation: Quat,
    back: Vec3,
    perspective: bool,
}

impl Facing {
    pub(super) fn from_view(view: &View) -> Self {
        let x = view.clip.row(0).truncate();
        let y = view.clip.row(1).truncate();
        // The W row is the viewing direction for perspective. Removing its
        // component from X keeps a jittered projection from rotating cards.
        let forward = view.clip.row(3).truncate().try_normalize();
        let back = forward.map_or_else(|| x.cross(y).normalize_or(Vec3::Z), |d| -d);
        let right = (x - back * x.dot(back))
            .try_normalize()
            .unwrap_or_else(|| back.any_orthonormal_vector());
        let rotation = Quat::from_mat3(&Mat3::from_cols(right, back.cross(right), back));
        Self {
            eye: view.eye,
            rotation,
            back,
            perspective: forward.is_some(),
        }
    }

    pub(super) fn place(&self, pose: &mut Presentation, b: Billboard) {
        let rotation = if let Some(axis) = b.axis {
            let y = Vec3::from_array(axis).normalize_or(Vec3::Y);
            // End-on, use the camera's right vector projected onto the
            // cross section. No fixed world axis is safe for an orbit.
            let side = y.cross(self.back);
            let x = if side.length_squared() > 1e-10 {
                side.normalize()
            } else {
                let right = self.rotation * Vec3::X;
                (right - y * right.dot(y))
                    .try_normalize()
                    .unwrap_or_else(|| y.any_orthonormal_vector())
            };
            Quat::from_mat3(&Mat3::from_cols(x, y, x.cross(y)))
        } else {
            self.rotation * Quat::from_rotation_z(b.roll)
        };
        let mut scale = Vec3::from_array(pose.scale);
        let mut point = Vec3::from_array(pose.translation);
        let to_eye = self.eye - point;
        let distance = to_eye.length();
        let towards = if self.perspective {
            to_eye.normalize_or(self.back)
        } else {
            self.back
        };
        // Keep the ground clearance constant when the viewing angle changes.
        // When looking along the horizon, cap the lift. Never cross the eye.
        // A directional card needs clearance along the view ray, independent
        // of altitude. Ground-anchored cards retain the vertical convention.
        let divisor = if b.axis.is_some() {
            1.
        } else {
            towards.y.abs().max(0.3)
        };
        let lift = |d: f32| (d / divisor).min(0.45 * distance);
        let pull = lift(b.clearance);
        point += towards * pull;
        if self.perspective && distance > 0. {
            scale *= 1. - pull / distance;
        }
        let up = rotation * Vec3::Y * scale.y;
        let origin = point - up * b.anchor;
        if let Some(clearance) = b.sort_clearance {
            // Sorting by attachment keeps different frames of one expanding
            // cloud together, even when their mesh centres climb apart.
            let center = origin + up * b.sort_center;
            pose.sort_offset += distance - lift(clearance) - center.distance(self.eye);
        }
        pose.translation = origin.to_array();
        pose.rotation = rotation.to_array();
        pose.scale = scale.to_array();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use art::{Mat4, Vec3, vec3};

    fn card(view: View, p: Vec3) -> Presentation {
        let mut pose = Presentation {
            translation: p.to_array(),
            scale: [20.; 3],
            sort_offset: 1.,
            ..Default::default()
        };
        let style = Billboard {
            anchor: 0.2,
            clearance: 4.,
            sort_center: 0.5,
            sort_clearance: Some(0.),
            roll: 0.25,
            axis: None,
        };
        Facing::from_view(&view).place(&mut pose, style);
        pose
    }

    #[test]
    fn billboard_keeps_projected_anchor_and_size_across_a_cut() {
        let p = vec3(-8., 0., 3.);
        for eye in [vec3(0., 32., 33.), vec3(12., 30., -16.)] {
            let clip = Mat4::perspective_rh(1., 1.5, 0.1, 1000.)
                * Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
            let v = View {
                eye,
                clip,
                px: 100.,
                compact: false,
            };
            let a = card(v, p);
            let q = Quat::from_array(a.rotation);
            let point = |t| Vec3::from_array(a.translation) + q * Vec3::Y * a.scale[1] * t;
            let same_pixel = |a, b| {
                clip.project_point3(a)
                    .truncate()
                    .distance(clip.project_point3(b).truncate())
                    < 0.00001
            };
            assert!(same_pixel(point(0.2), p));
            assert!(same_pixel(point(0.7), p + q * Vec3::Y * 10.));
            assert!((point(0.2).y - 4.).abs() < 0.0001);
            assert!(
                (a.sort_offset + point(0.5).distance(eye) - p.distance(eye) - 1.).abs() < 0.0001
            );
            assert!((q * Vec3::Z).dot(eye.normalize()) > 0.99999);
        }
    }

    #[test]
    fn axial_billboard_retains_barrel_and_depth_during_orbit() {
        let p = Vec3::ZERO;
        let axis = vec3(2., 1., 0.);
        let y = axis.normalize();
        for eye in [
            axis * 20.,
            -axis * 20.,
            vec3(11., 2., -8.),
            vec3(-1., 0., 0.),
        ] {
            let clip =
                Mat4::perspective_rh(1., 1.5, 0.1, 1000.) * Mat4::look_at_rh(eye, p, Vec3::Y);
            let v = View {
                eye,
                clip,
                px: 100.,
                compact: false,
            };
            let mut pose = Presentation {
                translation: p.to_array(),
                scale: [4., 6., 4.],
                sort_offset: 2.,
                ..Default::default()
            };
            let b = Billboard {
                axis: Some(axis.to_array()),
                anchor: 0.25,
                clearance: 2.,
                sort_clearance: Some(1.),
                sort_center: 0.5,
                ..Default::default()
            };
            Facing::from_view(&v).place(&mut pose, b);
            let q = Quat::from_array(pose.rotation);
            assert!(q.is_normalized() && (q * Vec3::Y).dot(y) > 0.99999);
            assert!((q * Vec3::Z).dot(eye.normalize()) > -1e-5);
            let at = |t| Vec3::from_array(pose.translation) + y * (pose.scale[1] * t);
            let dist = eye.length();
            let cap = 0.45 * dist;
            assert!((at(b.anchor).distance(eye) - (dist - cap.min(2.))).abs() < 1e-4);
            assert!(
                (pose.sort_offset + at(b.sort_center).distance(eye) - (2. + dist - cap.min(1.)))
                    .abs()
                    < 1e-4
            );
            let project = |p| clip.project_point3(p).truncate();
            assert!(project(at(0.25)).distance(project(p)) < 1e-4);
            assert!(project(at(0.35)).distance(project(p + 0.6 * y)) < 1e-4);
        }
    }

    #[test]
    fn billboard_handles_orthographic_and_coincident_eyes() {
        let mut v = View {
            eye: Vec3::Z,
            clip: Mat4::IDENTITY,
            px: 10.,
            compact: false,
        };
        let p = card(v, Vec3::X);
        assert_eq!(p.scale, [20.; 3]);
        v.clip = Mat4::perspective_rh(1., 1.5, 0.1, 1000.);
        let p = card(v, v.eye);
        assert_eq!(p.scale, [20.; 3]);
        assert!(p.translation.into_iter().all(f32::is_finite) && p.sort_offset.is_finite());
    }
}
