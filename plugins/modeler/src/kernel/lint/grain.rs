//! How a picture lies on a surface: how fine, and how far it is pulled.
use glam::{DMat2, DVec2, DVec3};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grain {
    /// Texels for a metre, the same in both directions.
    pub texels: f64,
    /// How many times longer than wide a texel is.
    pub pulled: f64,
    /// How many texels the triangle spans the long way.
    pub span: f64,
    /// Square metres.
    pub area: f64,
}

/// None for a triangle without area.
pub fn grain(at: [DVec3; 3], uv: [DVec2; 3], size: [f64; 2]) -> Option<Grain> {
    let (a, b) = (at[1] - at[0], at[2] - at[0]);
    let n = a.cross(b);
    let area = n.length() / 2.;
    if !(area > 0. && area.is_finite()) {
        return None;
    }
    let x = a.normalize();
    let y = n.normalize().cross(x);
    let flat = DMat2::from_cols(DVec2::new(a.length(), 0.), DVec2::new(b.dot(x), b.dot(y)));
    let on = [uv[1] - uv[0], uv[2] - uv[0]].map(|d| d * DVec2::from(size));
    let m = DMat2::from_cols(on[0], on[1]) * flat.inverse();
    // The longest and the shortest way that a metre reaches on the picture.
    let (sum, det) = (m.x_axis.length_squared() + m.y_axis.length_squared(), m.determinant().abs());
    let root = (sum * sum - 4. * det * det).max(0.).sqrt();
    let (long, short) = (((sum + root) / 2.).sqrt(), ((sum - root) / 2.).max(0.).sqrt());
    let span = on[0].length().max(on[1].length()).max((on[1] - on[0]).length());
    Some(Grain { texels: det.sqrt(), pulled: if short > 0. { long / short } else { f64::INFINITY }, span, area })
}
