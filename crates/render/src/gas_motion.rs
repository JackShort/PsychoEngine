//! Infer detail transport once per uploaded clip. Finite effects move with the
//! density centroid. Repeating columns use optical flow on adjacent samples since
//! their centre can stay still while fresh material continuously rises through it.
use glam::{Mat3, Vec3, vec3};
use world::gas::Clip;

#[derive(Clone, Copy)]
pub(super) struct Motion {
    velocity: Vec3, // density motion in fixed texels per clip second
    base: f32,      // base of the rising column, negative for translation
}

const STILL: Motion = Motion {
    velocity: Vec3::ZERO,
    base: -1.,
};

impl Motion {
    pub(super) fn fit(clip: &Clip) -> Self {
        if clip.info.frames < 2 {
            return STILL;
        }
        if clip.info.looped {
            // Consecutive source grids must align before differencing.
            if !clip.info.crops.is_empty() {
                return STILL;
            }
            Self::column(clip)
        } else {
            Self::burst(clip)
        }
    }
    pub(super) fn phase(self, seconds: f32) -> [f32; 4] {
        // Travel in common texels. The shader converts to tile periods once
        // per ray, keeping noise frequency in one place for artist iteration.
        let v = self.velocity;
        let displacement = v * seconds;
        if !displacement.is_finite() {
            return [0., 0., 0., -1.];
        }
        if self.base >= 0. {
            [v.x / v.y, displacement.y * 0.375, v.z / v.y, self.base]
        } else {
            displacement.extend(-1.).to_array()
        }
    }
    fn burst(clip: &Clip) -> Self {
        let info = &clip.info;
        let size = info.edge as usize;
        let stride = 4 * size.pow(3);
        let samples = info.frames.min(8);
        let (mut count, mut sum, mut sum2) = (0., 0., 0.);
        let (mut pos, mut prod) = (Vec3::ZERO, Vec3::ZERO);
        for i in 0..samples {
            let k = (i * (info.frames - 1) / (samples - 1)) as usize;
            let frame = &clip.voxels[k * stride..(k + 1) * stride];
            let (mut mass, mut first) = (0u64, [0u64; 3]);
            for (j, r) in frame.iter().step_by(4).enumerate() {
                if *r == 0 {
                    continue;
                }
                let weight = u64::from(*r);
                mass += weight;
                first[0] += (j % size) as u64 * weight;
                first[1] += (j / size % size) as u64 * weight;
                first[2] += (j / (size * size)) as u64 * weight;
            }
            if mass == 0 {
                continue;
            }
            let centre = Vec3::from_array(first.map(|x| x as f32 / mass as f32 + 0.5));
            let [x, y, z, w] = info.crops.get(k).copied().unwrap_or([0., 0., 0., 1.]);
            let p = vec3(x, y, z) * size as f32 + centre * w;
            let u = k as f32 / (info.frames - 1) as f32;
            let t = 1. - (1. - u).powf(1. / info.ease);
            count += 1.;
            sum += t;
            sum2 += t * t;
            pos += p;
            prod += t * p;
        }
        let det = count * sum2 - sum * sum;
        if det <= 1e-6 {
            return STILL;
        }
        let velocity = (prod * count - pos * sum) / (det * info.seconds);
        Self {
            velocity,
            base: -1.,
        }
    }
    fn column(clip: &Clip) -> Self {
        let info = &clip.info;
        let n = info.edge as usize;
        let stride = 4 * n * n * n;
        let count = info.frames as usize;
        let base = (-info.origin[1] * n as f32 / info.extent).clamp(0., n as f32);
        let mut gram = Mat3::ZERO;
        let mut rhs = Vec3::ZERO;
        let mut energy = 0.;
        for i in (0..count).step_by(count.div_ceil(8)) {
            let j = (i + 1) % count;
            let a = &clip.voxels[i * stride..(i + 1) * stride];
            let b = &clip.voxels[j * stride..(j + 1) * stride];
            for z in 1..n - 1 {
                for y in 1..n - 1 {
                    // Inverse of the vertical travel-time derivative in gas.wgsl
                    // scaled so the fitted velocity is the terminal one.
                    let h = (y as f32 + 0.5 - base).max(0.);
                    let rise = 0.25 / (1. + 32. / ((h + 2.) * (h + 2.)));
                    let row = 4 * n * (y + z * n);
                    for k in ((row + 4)..(row + 4 * (n - 1))).step_by(4) {
                        if u16::from(a[k]) + u16::from(b[k]) < 5 {
                            continue;
                        }
                        let rho = |p: usize| f32::from(a[p]) + f32::from(b[p]);
                        let diff = |d: usize| rho(k + d) - rho(k - d);
                        let g = rise * vec3(diff(4), diff(4 * n), diff(4 * n * n));
                        let dt = f32::from(a[k]) - f32::from(b[k]);
                        gram += Mat3::from_cols(g * g.x, g * g.y, g * g.z);
                        rhs += g * dt;
                        energy += dt * dt;
                    }
                }
            }
        }
        if energy <= 0. {
            return STILL;
        }
        // Small diagonal regularization keeps a planar field well-conditioned.
        let trace = gram.x_axis.x + gram.y_axis.y + gram.z_axis.z;
        if trace <= 0. {
            return STILL;
        }
        let v = (gram + Mat3::IDENTITY * (trace * 0.0001)).inverse() * rhs;
        if !v.is_finite() || v.dot(rhs) < energy * 0.1 || v.abs().max_element() > 2. {
            return STILL;
        }
        let velocity = v * (info.frames as f32 / info.seconds);
        let upward = v.y > 0. && v.y >= v.x.abs().max(v.z.abs());
        Self {
            velocity,
            base: if upward { base } else { -1. },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use world::gas::Info;
    fn sample() -> Clip {
        let info = Info {
            edge: 8,
            frames: 3,
            origin: [0.; 3],
            extent: 8.,
            seconds: 2.,
            ease: 1.,
            looped: false,
            extinction: 1.,
            emission: 1.,
            smoke: [0.; 3],
            heat: None,
            crops: vec![],
        };
        Clip {
            info,
            voxels: vec![0; 3 * 4 * 8 * 8 * 8],
        }
    }
    #[test]
    fn crops_do_not_translate_the_centroid() {
        let mut c = sample();
        let full = [0., 0., 0., 1.];
        c.info.crops = vec![full, [0.09375, 0.21875, 0.21875, 0.5], full];
        for (i, x) in [1, 3, 3].into_iter().enumerate() {
            c.voxels[4 * (i * 512 + 3 * 64 + 3 * 8 + x)] = 100;
        }
        assert!((Motion::fit(&c).velocity - Vec3::X).length() < 1e-5);
    }
    #[test]
    fn stationary_loop_has_no_drift() {
        let mut c = sample();
        c.info.looped = true;
        for i in 0..3 {
            c.voxels[4 * (i * 512 + 3 * 64 + 3 * 8 + 3)] = 100;
        }
        assert_eq!(Motion::fit(&c).velocity, Vec3::ZERO);
    }
}
