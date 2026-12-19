//! Classical Doppler ratio from the velocities along the line of sight.
use super::*;

/// Playback-rate ratio heard by the listener. `toward` is the unit vector
/// from the source to the listener and `scale` exaggerates or mutes the
/// effect. Speeds are held below 0.9 c and the result inside `bounds`.
pub fn ratio(
    c: f32,
    scale: f32,
    toward: Vec3,
    source: Vec3,
    listener: Vec3,
    bounds: [f32; 2],
) -> f32 {
    if scale == 0. {
        return 1.;
    }
    let limit = 0.9 * c;
    let approach = (source.dot(toward) * scale).clamp(-limit, limit);
    let recede = (listener.dot(toward) * scale).clamp(-limit, limit);
    ((c - recede) / (c - approach)).clamp(bounds[0], bounds[1])
}
