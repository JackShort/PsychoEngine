// Scalar wasm32 arithmetic, with no calls to an ambient platform math library.
use core::ops::{Add, AddAssign, Mul, Sub, SubAssign};

#[repr(C)]
#[derive(Default, Clone, Copy, PartialEq)]
pub struct V(pub f32, pub f32, pub f32);
pub type Quat = [f32; 4];
pub const ZERO: V = V(0., 0., 0.);
impl Add for V {
    type Output = Self;
    #[inline(always)]
    fn add(self, b: Self) -> Self {
        V(self.0 + b.0, self.1 + b.1, self.2 + b.2)
    }
}
impl AddAssign for V {
    #[inline(always)]
    fn add_assign(&mut self, b: Self) {
        *self = *self + b;
    }
}
impl Sub for V {
    type Output = Self;
    #[inline(always)]
    fn sub(self, b: Self) -> Self {
        V(self.0 - b.0, self.1 - b.1, self.2 - b.2)
    }
}
impl SubAssign for V {
    #[inline(always)]
    fn sub_assign(&mut self, b: Self) {
        *self = *self - b;
    }
}
impl Mul<f32> for V {
    type Output = Self;
    #[inline(always)]
    fn mul(self, k: f32) -> Self {
        V(self.0 * k, self.1 * k, self.2 * k)
    }
}

// Rust no_std does not expose f32::sqrt on this target. The optimized
// portable module links sqrtf to the scalar Wasm f32.sqrt instruction.
// The package validator rejects undeclared imports at build time.
unsafe extern "C" {
    fn sqrtf(x: f32) -> f32;
}
#[inline(always)]
pub fn root(r: f32) -> f32 {
    if r >= 1e-16 {
        // The nonnegative branch excludes NaN and invalid domains.
        unsafe { sqrtf(r) }
    } else {
        0.
    }
}
impl V {
    #[inline(always)]
    pub fn from([x, y, z]: [f32; 3]) -> Self {
        V(x, y, z)
    }
    #[inline(always)]
    pub fn xyz(self) -> [f32; 3] {
        [self.0, self.1, self.2]
    }
    #[inline(always)]
    pub fn packed(self, w: f32) -> [f32; 4] {
        [self.0, self.1, self.2, w]
    }
    #[inline(always)]
    pub fn dot(self, b: Self) -> f32 {
        self.0 * b.0 + self.1 * b.1 + self.2 * b.2
    }
    #[inline(always)]
    pub fn cross(self, b: Self) -> Self {
        V(
            self.1 * b.2 - self.2 * b.1,
            self.2 * b.0 - self.0 * b.2,
            self.0 * b.1 - self.1 * b.0,
        )
    }
    #[inline(always)]
    pub fn sq(self) -> f32 {
        self.dot(self)
    }
    #[inline(always)]
    pub fn len(self) -> f32 {
        root(self.sq())
    }
    pub fn limit(self, max: f32) -> Self {
        let r = self.sq();
        if r > max * max {
            self * (max / root(r))
        } else {
            self
        }
    }
    pub fn rotate(self, [x, y, z, w]: Quat) -> Self {
        self.rotate_parts(V(x, y, z), w)
    }
    // Separating the vector and scalar parts lets the wardrobe loop keep
    // its intermediates in scalar Wasm locals. Other sites share rotate().
    #[inline(always)]
    pub fn rotate_parts(self, u: V, w: f32) -> Self {
        if u.0 == 0. && u.1 == 0. && u.2 == 0. {
            return self;
        }
        let t = u.cross(self) * 2.;
        self + t * w + u.cross(t)
    }
    pub fn unrotate(self, q: Quat) -> Self {
        self.rotate([-q[0], -q[1], -q[2], q[3]])
    }
}
