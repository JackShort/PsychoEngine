//! Principal moments of a symmetric body-space inertia tensor.
//!
//! Both the native authoring planner and the runtime mass-separation solver use
//! the same deterministic double-precision Jacobi basis backed by `libm::sqrt`.

pub type Diag = [f64; 3];
pub type Rotation = [f64; 4];

/// Diagonalize a symmetric body-space inertia tensor `(Ixx, Iyy, Izz)` with
/// off-diagonal cross terms `(Iyz, Izx, Ixy)` using Jacobi rotations.
///
/// The returned unit XYZW quaternion maps principal axes to the original body
/// frame. Aligned tensors keep their identity basis without permuting axes.
pub fn axes(mut d: Diag, mut cross: Diag) -> Option<(Diag, Rotation)> {
    let mut q = [0.0, 0.0, 0.0, 1.0];
    if d.iter().any(|v| !v.is_finite() || *v <= 0.0) || cross.iter().any(|v| !v.is_finite()) {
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
            let r = (d[j] - d[i]) / (2.0 * a);
            let t = if r < 0.0 { -1.0 } else { 1.0 } / (r.abs() + libm::sqrt(1.0 + r * r));
            let c = 1.0 / libm::sqrt(1.0 + t * t);
            let s = t * c;
            d[i] -= a * t;
            d[j] += a * t;
            let u = cross[j];
            let v = cross[i];
            cross[k] = 0.0;
            cross[j] = c * u - s * v;
            cross[i] = s * u + c * v;
            // Columns are multiplied by a rotation about +k by -atan(t).
            let w = libm::sqrt(0.5 * (1.0 + c));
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
        .any(|v| !v.is_finite() || *v <= 0.0 || 2.0 * v > total + 2e-6 * scale)
        || cross.iter().any(|v| v.abs() > 5e-13 * scale)
    {
        return None;
    }
    let l2 = q.iter().map(|x| x * x).sum::<f64>();
    if !(0.99..1.01).contains(&l2) {
        return None;
    }
    let norm = if q[3] < 0.0 { -1.0 } else { 1.0 } / libm::sqrt(l2);
    let q = q.map(|x| {
        let v = x * norm;
        if v == 0.0 { 0.0 } else { v }
    });
    Some((d, q))
}
