//! Quaternion and fitted-frame math for arbitrary articulated profiles.
use crate::{math::*, psy::Pose};
pub const IDENTITY: V4 = [0., 0., 0., 1.];
pub const UP: V3 = [0., 1., 0.];
pub const FORWARD: V3 = [0., 0., 1.];
pub fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
pub fn qinv(q: V4) -> V4 {
    [-q[0], -q[1], -q[2], q[3]]
}
pub fn qmul(q: V4, r: V4) -> V4 {
    let a = xyz(q);
    let b = xyz(r);
    let u = add(add(scale(a, r[3]), scale(b, q[3])), cross(a, b));
    row(u, q[3] * r[3] - dot(a, b))
}
pub fn qmix(a: V4, b: V4, t: f32) -> V4 {
    let b = if dot(xyz(a), xyz(b)) + a[3] * b[3] < 0. {
        scale(b, -1.)
    } else {
        b
    };
    normalized(lerp(a, b, saturate(t)), a)
}
pub fn rot(q: V4, x: V3) -> V3 {
    let u = xyz(q);
    let d = cross(u, x);
    add(x, scale(add(scale(d, q[3]), cross(u, d)), 2.))
}
pub fn turn(a: V3, b: V3) -> V4 {
    let first = normalized(a, UP);
    let end = normalized(b, UP);
    let w = 1. + dot(first, end);
    if w < 0.00001 {
        return row(orthogonal(first), 0.);
    }
    normalized(row(cross(first, end), w), IDENTITY)
}
pub fn orthogonal(v: V3) -> V3 {
    normalized(
        cross(v, if v[1].abs() < 0.86 { UP } else { FORWARD }),
        [1., 0., 0.],
    )
}
pub fn length(v: V3) -> f32 {
    root(dot(v, v))
}
pub fn limited(v: V3, max: f32) -> V3 {
    let n = dot(v, v);
    if n > max * max && n > 0.00000001 {
        scale(v, max / root(n))
    } else {
        v
    }
}
pub fn row(v: V3, w: f32) -> V4 {
    [v[0], v[1], v[2], w]
}
pub fn local(frame: &Pose, p: V3) -> V3 {
    let d = rot(qinv(frame.rotation), sub(p, frame.translation));
    core::array::from_fn(|i| d[i] / frame.scale[i].max(0.0001))
}
pub fn world(frame: &Pose, p: V3) -> V3 {
    let d = core::array::from_fn(|i| p[i] * frame.scale[i]);
    add(frame.translation, rot(frame.rotation, d))
}
pub fn limit_cone(axis: V3, want: V3, c: f32) -> V3 {
    let z = dot(axis, want);
    if z >= c {
        return want;
    }
    let side = normalized(sub(want, scale(axis, z)), orthogonal(axis));
    add(scale(axis, c), scale(side, root(1. - c * c)))
}
pub fn identity() -> Pose {
    Pose {
        translation: [0.; 3],
        rotation: IDENTITY,
        scale: [1.; 3],
    }
}
