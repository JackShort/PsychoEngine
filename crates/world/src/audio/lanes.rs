//! Four numbers at once, for x86-64. Each lane goes through the same IEEE
//! operations in the same order as it would alone, so a register changes the
//! speed and no bit of the sound.
use std::arch::x86_64::*;
use std::ops::{Add, Mul, Sub};

// SAFETY, for every block here: all of these belong to SSE2, which each
// processor of this kind has.
#[derive(Clone, Copy)]
pub(super) struct Four(__m128);
impl Four {
    #[inline(always)]
    pub fn new(v: [f32; 4]) -> Self {
        Self(unsafe { _mm_setr_ps(v[0], v[1], v[2], v[3]) })
    }
    #[inline(always)]
    pub fn all(v: f32) -> Self {
        Self(unsafe { _mm_set1_ps(v) })
    }
    /// The last two lanes, in place of the first two.
    #[inline(always)]
    pub fn high(self) -> Self {
        Self(unsafe { _mm_movehl_ps(self.0, self.0) })
    }
    /// The whole part and the rest. For numbers from 0 to a billion.
    #[inline(always)]
    pub fn split(self) -> ([i32; 4], Self) {
        let mut out = [0i32; 4];
        unsafe {
            let whole = _mm_cvttps_epi32(self.0);
            _mm_storeu_si128(out.as_mut_ptr().cast(), whole);
            (out, Self(_mm_sub_ps(self.0, _mm_cvtepi32_ps(whole))))
        }
    }
    #[inline(always)]
    pub fn get(self) -> [f32; 4] {
        let mut out = [0.; 4];
        unsafe { _mm_storeu_ps(out.as_mut_ptr(), self.0) };
        out
    }
}
impl Add for Four {
    type Output = Self;
    #[inline(always)]
    fn add(self, other: Self) -> Self {
        Self(unsafe { _mm_add_ps(self.0, other.0) })
    }
}
impl Sub for Four {
    type Output = Self;
    #[inline(always)]
    fn sub(self, other: Self) -> Self {
        Self(unsafe { _mm_sub_ps(self.0, other.0) })
    }
}
impl Mul for Four {
    type Output = Self;
    #[inline(always)]
    fn mul(self, other: Self) -> Self {
        Self(unsafe { _mm_mul_ps(self.0, other.0) })
    }
}
