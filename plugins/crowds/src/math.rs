pub type V = [f32; 3];
pub type Row = [f32; 4];
pub const ZERO: V = [0.; 3];
pub const Z: V = [0., 0., 1.];
#[inline(always)]
pub fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
#[inline(always)]
pub fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
#[inline(always)]
pub fn mul(a: V, b: f32) -> V {
    [a[0] * b, a[1] * b, a[2] * b]
}
#[inline(always)]
pub fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
#[inline(always)]
pub fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
#[inline(always)]
pub fn flat(a: V) -> V {
    [a[0], 0., a[2]]
}
#[inline(always)]
pub fn side(a: V) -> V {
    [a[2], 0., -a[0]]
}
#[inline(always)]
pub fn row(a: V, b: f32) -> Row {
    [a[0], a[1], a[2], b]
}
#[inline(always)]
pub fn length(a: V) -> f32 {
    sqrt(dot(a, a))
}
#[inline(always)]
pub fn unit(a: V) -> V {
    mul(a, 1. / length(a).max(1e-7))
}
#[inline(always)]
pub fn limit(a: V, w: f32) -> V {
    let d = dot(a, a);
    if d > w * w { mul(a, w / sqrt(d)) } else { a }
}
#[inline(always)]
pub fn ramp(v: f32) -> f32 {
    v.clamp(0., 1.)
}
#[inline(always)]
pub fn smooth(v: f32) -> f32 {
    let x = ramp(v);
    x * x * (3. - 2. * x)
}
#[inline(always)]
pub fn sqrt(v: f32) -> f32 {
    if v <= 1e-16 {
        return 0.;
    }
    let mut r = f32::from_bits((v.to_bits() >> 1) + 0x1fc00000);
    r = 0.5 * (r + v / r);
    r = 0.5 * (r + v / r);
    r = 0.5 * (r + v / r);

    r
}
pub fn sin(v: f32) -> f32 {
    let mut x = v % core::f32::consts::TAU;
    if x > core::f32::consts::PI {
        x -= core::f32::consts::TAU;
    }
    if x < -core::f32::consts::PI {
        x += core::f32::consts::TAU;
    }
    if x > core::f32::consts::FRAC_PI_2 {
        x = core::f32::consts::PI - x;
    }
    if x < -core::f32::consts::FRAC_PI_2 {
        x = -core::f32::consts::PI - x;
    }
    let q = x * x;
    x * (1.
        + q * (-0.16666667
            + q * (0.008333333 + q * (-0.0001984127 + q * (0.000002755732 - q * 0.00000002505)))))
}
#[inline(always)]
pub fn cos(x: f32) -> f32 {
    sin(x + core::f32::consts::FRAC_PI_2)
}
#[inline(always)]
pub fn rotate(v: V, q: Row) -> V {
    let u = [q[0], q[1], q[2]];
    let w = mul(cross(u, v), 2.);
    add(v, add(mul(w, q[3]), cross(u, w)))
}
pub fn local(v: V, f: V) -> V {
    add(mul(side(f), v[0]), [f[0] * v[2], v[1], f[2] * v[2]])
}
pub fn noise(mut n: u32) -> f32 {
    n = (n ^ (n >> 16)).wrapping_mul(0x21f0aaad);
    n = (n ^ (n >> 15)).wrapping_mul(0x735a2d97);
    ((n ^ (n >> 15)) >> 8) as f32 / 16777216.
}

// Rotate local forward. Keep the same operation order as rotate(Z, q),
// including the final +0 on X and Y to canonicalize signed zeros.
#[inline(always)]
pub fn forward(q: Row) -> V {
    let x = q[0] * 2.;
    let y = q[1] * 2.;
    [
        0. + (y * q[3] + q[2] * x),
        0. + (-x * q[3] + q[2] * y),
        1. + (q[0] * -x - q[1] * y),
    ]
}
