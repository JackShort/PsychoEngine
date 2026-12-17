//! Metric textile panels shared by the static wardrobe cooker and the cast.
//! The top edge is the pinned selvage. Local +X crosses the panel, -Y
//! follows gravity and -Z is the outer face of a hanging back panel.
use crate::{Mat4, PI, TAU, Vec3, vec3};

#[derive(Debug, Clone, Copy)]
pub struct Pattern {
    pub width: f32,
    pub hem: f32,
    pub length: f32,
    pub wrap: f32,
    pub trail: f32,
    pub pleats: f32,
    pub depth: f32,
}

impl Pattern {
    /// Pleats fan from the collar and drift in phase down the grain. Their
    /// broad central section leaves room for an embroidered design.
    pub fn point(&self, u: f32, v: f32) -> Vec3 {
        let side = u * 2. - 1.;
        let edge = side * side;
        let span = self.width + (self.hem - self.width) * v * (1.27 - 0.27 * v);
        let sweep = self.trail * v * (0.47 + 0.53 * v);
        let fold = side * PI * self.pleats - 0.48 * (side * 4.1 - 1.73 * v).sin() + 0.55 * v;
        let valley = (fold + 0.37 * (fold + 0.7).sin()).cos();
        let bundling = 0.46 + 0.54 * v * (2. - v);
        let ripples = self.depth * bundling * (valley + 0.24 * (fold * 1.66 - v * 4.15).sin());
        let gather = self.wrap * edge * (1. - 0.44 * v);
        let line = self.length * (v + (0.036 - v * 0.112) * edge);
        let scallop = self.depth * v * (0.38 * valley + 0.39 * (side * 4.3 + 0.7).sin());
        let collar = 0.46 * (0.37 * 0.7f32.sin()).cos();
        vec3(
            0.5 * side * span,
            -line + scallop,
            -sweep + gather - ripples + self.depth * collar,
        )
    }
}

/// Differentiate the folded *surface*, independent of its triangulation.
/// The stencil scales with the sampling pitch so unresolved folds average
/// out on coarser levels. UVs are clamped at the four bound edges.
pub fn frame(f: impl Fn(f32, f32) -> Vec3, u: f32, v: f32, du: f32, dv: f32) -> Vec3 {
    let a = f((u + du).min(1.), v) - f((u - du).max(0.), v);
    let b = f(u, (v + dv).min(1.)) - f(u, (v - dv).max(0.));
    a.cross(b).normalize_or(Vec3::NEG_Z)
}

#[derive(Clone, Copy)]
pub struct Drive {
    pub seconds: f32,
    pub seed: f32,
    pub cycle: f32,
    pub speed: f32,
    pub heading: f32,
    pub wind: f32,
    pub bend: f32,
}

/// Secondary poses are functions of *current* presentation inputs. No
/// integrator state can leak through a cut, a reset or a film sample.
impl Drive {
    pub fn panels(self, root: Mat4, saddle: bool) -> [Mat4; 2] {
        let run = (self.speed / 4.6).clamp(0., 1.);
        let wind = self.wind.clamp(0., 2.);
        let phase = self.seed * TAU + self.seconds * 3.87;
        let stride = self.cycle * TAU;
        let (across, along) = (1.17 - self.heading).sin_cos();
        let breeze = wind * (0.69 + 0.31 * (phase * 0.59).sin());
        let (bob, beat) = stride.sin_cos();
        let sway = (across * breeze * 0.066 + run * bob * 0.029)
            + (phase * 0.77).sin() * (wind * 0.029 + run * 0.018);
        std::array::from_fn(|i| {
            let side = i as f32 * 2. - 1.;
            let wave = (phase + 0.93 * side).sin();
            let ripple = (phase * 1.69 + side * 1.37).cos();
            let flap = (wave + 0.49 * ripple) * wind + run * (0.68 * beat + 0.41 * bob * side);
            let (offset, pitch, twist) = if saddle {
                // The girth arrests the middle of the blanket. Free corners
                // lift outward, never through the barrel of the mount.
                let lift = 0.016 * (wind + run + 0.68 * flap).max(0.);
                (
                    vec3(lift * side, 0.65 * lift, -0.36 * lift),
                    0.,
                    0.028 * side * flap,
                )
            } else {
                let lift = (0.048 * flap + 0.041 * breeze * along).clamp(-0.071, 0.12);
                (
                    vec3(sway, 0.29 * lift, -0.31 * lift),
                    self.bend + 0.83 * lift,
                    (0.032 * flap + sway * 0.41).clamp(-0.097, 0.097),
                )
            };
            root * Mat4::from_translation(offset)
                * Mat4::from_rotation_x(pitch)
                * Mat4::from_rotation_y(twist)
        })
    }
}

// A human uses 30 imported joints from index 16. A fitted quadruped
// reserves 4..9 for reins and 12..15 for the four foot contacts.
pub const BACK_DRIVERS: usize = 46;
pub const SIDE_DRIVERS: usize = 10;
pub const BACK: u8 = 15;

/// Match the three-way skin in main.wgsl, including its nonuniform notch
/// around a tied belt. Both wings use one continuous downstream falloff.
pub fn point(m: &[Mat4], bone: u8, position: Vec3, u: f32, v: f32) -> Vec3 {
    let p = m[bone as usize].transform_point3(position);
    let (first, blend, free) = if bone == BACK {
        (BACK_DRIVERS, u, v)
    } else {
        let edge = u * 2. - 1.;
        (
            SIDE_DRIVERS,
            if position.x > 0. { 1. } else { 0. },
            v * v * edge * edge,
        )
    };
    let a = m[first].transform_point3(position);
    let b = m[first + 1].transform_point3(position);
    p.lerp(a.lerp(b, blend), free)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pins_and_belt_remain_in_material_coordinates() {
        let root = Mat4::from_rotation_y(0.71) * Mat4::from_translation(vec3(0.1, 1.5, -1.));
        let p = vec3(-0.2, -0.91, -0.32);
        let rest = root.transform_point3(p);
        let mut peak = [0.0f32; 2];
        for frame in 0..480 {
            let seconds = frame as f32 / 60.;
            let driver = Drive {
                seconds,
                seed: 0.8,
                cycle: (seconds * 2.1).fract(),
                speed: 6.,
                heading: seconds,
                wind: 2.,
                bend: 0.,
            };
            for (i, (bone, first)) in [(BACK, BACK_DRIVERS), (0, SIDE_DRIVERS)]
                .into_iter()
                .enumerate()
            {
                let mut m = [root; 48];
                let sample = driver.panels(root, i == 1);
                assert_eq!(sample, driver.panels(root, i == 1));
                m[first..first + 2].copy_from_slice(&sample);
                assert_eq!(point(&m, bone, p, 0.21, 0.), rest);
                if i == 1 {
                    assert_eq!(point(&m, bone, p, 0.5, 1.), rest);
                }
                let hem = point(&m, bone, p, 0., 1.);
                peak[i] = peak[i].max(hem.distance(rest));
            }
        }
        assert!(peak[0] > 0.05 && peak[0] < 0.33);
        assert!(peak[1] > 0.01 && peak[1] < 0.16);
    }
}
