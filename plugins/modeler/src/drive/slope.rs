//! How a car leans on the ground it is put on.
use super::Wheel;
use glam::{DMat3, DQuat, DVec3};

/// The turn from upright to the slope under the wheels, and how far that slope
/// passes above the middle of the car. `height` gives the ground at a place in
/// the car's own directions, measured from the ground under its middle.
pub fn lean(wheels: &[Wheel], height: impl Fn(DVec3) -> f64) -> (DQuat, f64) {
    // The even slope that comes closest to the ground at every wheel.
    let (mut sum, mut known) = (DMat3::ZERO, DVec3::ZERO);
    for w in wheels {
        let row = DVec3::new(1., w.at.x, w.at.z);
        sum += DMat3::from_cols(row * row.x, row * row.y, row * row.z);
        known += row * height(w.at);
    }
    // Two wheels, or all of them in a line, say nothing about the other way.
    if sum.determinant().abs() < 1e-6 {
        return (DQuat::IDENTITY, known.x / wheels.len().max(1) as f64);
    }
    let DVec3 { x: up, y: right, z: back } = sum.inverse() * known;
    (DQuat::from_rotation_arc(DVec3::Y, DVec3::new(-right, 1., -back).normalize()), up)
}
/// Which way a turned thing faces, without its lean.
pub fn heading(turn: DQuat) -> DQuat {
    let ahead = turn * DVec3::Z;
    DQuat::from_rotation_y(ahead.x.atan2(ahead.z))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_car_leans_with_an_even_slope_whichever_way_it_faces() {
        let wheel = |x: f64, z: f64| Wheel { group: 0, hub: None, at: DVec3::new(x, 0.3, z), axle: DVec3::X, radius: 0.3, width: 0.2 };
        let wheels = [wheel(-0.7, -1.2), wheel(0.7, -1.2), wheel(-0.7, 1.6), wheel(0.7, 1.6)];
        let (turn, up) = lean(&wheels, |p| 0.1 + 0.3 * p.x - 0.2 * p.z);
        assert!((up - 0.1).abs() < 1e-9);
        // Both directions of the car lie in the slope.
        for way in [DVec3::X, DVec3::Z] {
            let on = turn * way;
            assert!((on.y - 0.3 * on.x + 0.2 * on.z).abs() < 1e-9, "{on}");
        }
        assert!((heading(turn * DQuat::from_rotation_y(1.)).to_scaled_axis().y - 1.).abs() < 0.1);
    }
}
