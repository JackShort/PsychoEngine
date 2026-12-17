//! Principal moments of a symmetric body-space inertia tensor. Both the
//! authoring module and the simulation guest use the same deterministic basis.
type D = [f64; 3];
type Rotation = [f64; 4];
fn root(x: f64) -> f64 {
    // The simulation guest is no_std. All inputs here are positive, normal
    // values. Five Newton iterations reach double precision without imports.
    let mut guess = f64::from_bits((x.to_bits() >> 1) + 0x1ff8000000000000);
    for _ in 0..5 {
        guess = 0.5 * (guess + x / guess);
    }
    guess
}

/// The three cross terms are Iyz, Izx, Ixy. The quaternion maps principal
/// axes to the original body. Do not sort eigenpairs or permute an aligned rig.
pub fn axes(mut d: D, mut cross: D) -> Option<(D, Rotation)> {
    let mut q = [0., 0., 0., 1.];
    if d.iter().any(|v| !v.is_finite() || *v <= 0.) || cross.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let scale = d[0].max(d[1]).max(d[2]);
    for _ in 0..8 {
        let mut moved = false;
        for i in 0..3 {
            let j = (i + 1) % 3;
            let k = (i + 2) % 3;
            let a = cross[k];
            if a.abs() <= 2e-15 * scale {
                continue;
            }
            moved = true;
            let r = (d[j] - d[i]) / (2. * a);
            let t = if r < 0. { -1. } else { 1. } / (r.abs() + root(1. + r * r));
            let c = 1. / root(1. + t * t);
            let s = t * c;
            d[i] -= a * t;
            d[j] += a * t;
            let u = cross[j];
            let v = cross[i];
            cross[k] = 0.;
            cross[j] = c * u - s * v;
            cross[i] = s * u + c * v;
            // Columns are multiplied by a rotation about +k by -atan(t).
            let w = root(0.5 * (1. + c));
            let z = -0.5 * s / w;
            let old = q;
            q[i] = w * old[i] + z * old[j];
            q[j] = w * old[j] - z * old[i];
            q[k] = w * old[k] + z * old[3];
            q[3] = w * old[3] - z * old[k];
        }
        if !moved {
            break;
        }
    }
    let total = d[0] + d[1] + d[2];
    if d.iter()
        .any(|v| !v.is_finite() || *v <= 0. || 2. * v > total + 2e-6 * scale)
        || cross.iter().any(|v| v.abs() > 5e-13 * scale)
    {
        return None;
    }
    let l2 = q.iter().map(|x| x * x).sum::<f64>();
    if !(0.99..1.01).contains(&l2) {
        return None;
    }
    let norm = if q[3] < 0. { -1. } else { 1. } / root(l2);
    Some((d, q.map(|x| x * norm)))
}
