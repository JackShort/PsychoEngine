//! Fixed-size arithmetic for the no_std guest. All public inputs are bounded.
pub type V3 = [f32; 3];
pub type V4 = [f32; 4];

pub fn sq(x: f32) -> f32 {
    x * x
}
pub fn len_sq<const N: usize>(v: [f32; N]) -> f32 {
    v.iter().fold(0., |sum, &x| sum + sq(x))
}
pub fn sub<const N: usize>(a: [f32; N], b: [f32; N]) -> [f32; N] {
    core::array::from_fn(|i| a[i] - b[i])
}
pub fn add(a: V3, b: V3) -> V3 {
    core::array::from_fn(|i| a[i] + b[i])
}
pub fn scale<const N: usize>(v: [f32; N], k: f32) -> [f32; N] {
    v.map(|x| x * k)
}
pub fn xyz(v: V4) -> V3 {
    [v[0], v[1], v[2]]
}
pub fn lerp<const N: usize>(a: [f32; N], b: [f32; N], k: f32) -> [f32; N] {
    core::array::from_fn(|i| a[i] + (b[i] - a[i]) * k)
}
pub fn root(x: f32) -> f32 {
    if x <= 1e-15 {
        return 0.;
    }
    let mut guess = f32::from_bits(0x1fc00000 + (x.to_bits() >> 1));
    for _ in 0..4 {
        guess = 0.5 * (guess + x / guess);
    }
    guess
}
pub fn normalized<const N: usize>(v: [f32; N], fallback: [f32; N]) -> [f32; N] {
    let n = len_sq(v);
    if n < 0.000001 {
        fallback
    } else {
        scale(v, 1. / root(n))
    }
}
pub fn saturate(x: f32) -> f32 {
    x.clamp(0., 1.)
}
pub fn smooth(x: f32) -> f32 {
    let t = saturate(x);
    t * t * (3. - 2. * t)
}
pub fn hash(mut seed: u32) -> u32 {
    seed ^= seed >> 16;
    seed = seed.wrapping_mul(0x7feb352d);
    seed ^= seed >> 15;
    seed.wrapping_mul(0x846ca68b) ^ (seed >> 16)
}
// Periodic sine approximation, phase in cycles. No platform math library.
pub fn wave(phase: f32) -> f32 {
    let t = phase - phase as u32 as f32;
    let x = 2. * t - if t > 0.5 { 2. } else { 0. };
    let y = 4. * x * (1. - x.abs());
    y + 0.225 * (y * y.abs() - y)
}
