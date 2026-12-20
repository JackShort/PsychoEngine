//! Sun shadow cascades beyond the near and far pair. The pair keeps its
//! own textures and public bindings. The wider cascades share one depth
//! array, are centred on the same focus and refresh on a stagger, since a
//! shadow hundreds of metres away moves little between frames.
use art::*;
use serde_json::{Value, json};

/// Distant cascades of the depth array.
pub const DISTANT: usize = 2;
const WIDTHS: [f32; DISTANT] = [384., 1024.];
/// Layer of the depth array that holds the detail cascade: a small square
/// around the near part of the view, finer than the near cascade, drawn
/// every frame. Shading names it cascade 4.
pub const DETAIL: usize = DISTANT;
/// Layers of the depth array.
pub const LAYERS: usize = DISTANT + 1;
/// Metres across the detail cascade in every profile, so its texel is
/// this over the profile's sun map side: 3.9 mm at 2048 texels.
pub const DETAIL_WIDTH: f32 = 8.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plan {
    /// Distant cascades in use, after the near and far pair.
    pub distant: usize,
    /// Frames between refreshes of each distant cascade.
    pub interval: [u32; DISTANT],
    /// Blocker search and filter taps of the soft filter, or zero.
    pub taps: [u32; 2],
    /// Whether the detail cascade is drawn and shaded.
    pub detail: bool,
}
impl Plan {
    pub fn new(compact: bool, offline: bool, cascades: bool, soft: bool) -> Self {
        let distant = match (cascades, compact) {
            (false, _) => 0,
            (true, true) => 1,
            (true, false) => DISTANT,
        };
        // The compact profile keeps its single comparison per pixel.
        let taps = match (soft && !compact, offline) {
            (false, _) => [0, 0],
            (true, false) => [8, 12],
            (true, true) => [16, 24],
        };
        Self { distant, interval: if offline { [1, 1] } else if compact { [3, 3] } else { [2, 4] }, taps, detail: false }
    }
    pub fn width(layer: usize) -> f32 {
        WIDTHS[layer]
    }
    /// Cascades that the shader walks, including the near and far pair.
    pub fn count(&self) -> u32 {
        2 + self.distant as u32
    }
    /// A layer renders when its turn comes, on a cut, or when it has no
    /// depth yet. Offsetting by the layer keeps two refreshes off one frame.
    pub fn due(&self, layer: usize, frame: u32, fresh: bool) -> bool {
        layer < self.distant && (fresh || (frame + layer as u32) % self.interval[layer] == 0)
    }
    /// World radius around the focus inside which a caster can reach a
    /// distant layer's square at any sun azimuth, or zero for an unused layer.
    pub fn casters(&self, layer: usize) -> f32 {
        if layer < self.distant { WIDTHS[layer] * 0.5 * std::f32::consts::SQRT_2 } else { 0. }
    }
    /// The same radius for the near and far pair, whose own caster rule
    /// is a distance from the eye. With distant cascades a far eye must not
    /// leave a hole around the focus, so the pair also takes these casters.
    pub fn pair(&self) -> f32 {
        if self.distant > 0 { 148. * 0.5 * std::f32::consts::SQRT_2 } else { 0. }
    }
    /// Shadows reach this far from the focus along the ground.
    pub fn reach(&self) -> f32 {
        if self.distant == 0 { 74. } else { WIDTHS[self.distant - 1] * 0.5 }
    }
}
/// Centre of the detail cascade: half its width along the view, or the
/// focus when that is nearer, so a camera close over the ground keeps the
/// ground it looks at inside the square.
pub fn detail_center(eye: Vec3, focus: Vec3) -> Vec3 {
    let ahead = focus - eye;
    let distance = ahead.length();
    if distance < 1e-4 { eye } else { eye + ahead * ((0.5 * DETAIL_WIDTH).min(distance) / distance) }
}
/// Orthographic light view of a square `width` metres wide around
/// `center`, snapped to whole texels so a moving focus does not shimmer.
/// `reach` is how far the view extends toward and away from the sun.
pub fn matrix(center: Vec3, sun: Vec3, width: f32, res: u32, reach: f32) -> Mat4 {
    let up = if sun.y.abs() > 0.992 { Vec3::Z } else { Vec3::Y };
    let basis = Mat4::look_to_rh(Vec3::ZERO, -sun, up);
    let pitch = width / res as f32;
    let q = basis.transform_point3(center);
    let eye = vec3((q.x / pitch).round() * pitch, (q.y / pitch).round() * pitch, q.z + reach);
    let view = Mat4::from_translation(-eye) * basis;
    let h = width * 0.5;
    Mat4::orthographic_rh(-h, h, -h, h, 0.01, 2. * reach + 11.) * view
}
/// Depth reach of a distant cascade. A low sun puts a caster at the edge
/// of the square about half a width nearer the light than the focus.
pub fn reach(width: f32) -> f32 {
    width * 0.5 + 96.
}
pub fn report(plan: &Plan, near: f32, side: u32, distant_side: u32) -> Value {
    let mut widths = vec![near, 148.];
    widths.extend((0..plan.distant).map(Plan::width));
    let texels: Vec<f32> = widths.iter().enumerate().map(|(i, w)| w / if i < 2 { side } else { distant_side } as f32).collect();
    let refresh = &[1, 1, plan.interval[0], plan.interval[1]][..plan.count() as usize];
    let detail = if plan.detail {
        json!({"enabled":true,"widthM":DETAIL_WIDTH,"texelM":DETAIL_WIDTH/distant_side as f32,"refreshFrames":1,
            "centre":"half its width along the view, or the focus when nearer","casters":"the near pair's"})
    } else {
        json!({"enabled":false})
    };
    json!({"cascades":plan.count(),"widthsM":widths,"texelM":texels,"reachM":plan.reach(),
        "resolution":[side,distant_side],"refreshFrames":refresh,"detail":detail,
        "filter":if plan.taps[1]>0{"blocker search and variable disk"}else{"fixed comparison"},
        "blockerTaps":plan.taps[0],"filterTaps":plan.taps[1],"softShadows":plan.taps[1]>0})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_add_cascades_and_overrides_restore_the_pair() {
        let standard = Plan::new(false, false, true, true);
        let compact = Plan::new(true, false, true, true);
        let film = Plan::new(false, true, true, true);
        assert_eq!((standard.count(), compact.count(), film.count()), (4, 3, 4));
        assert_eq!((standard.reach(), compact.reach()), (512., 192.));
        assert_eq!((standard.taps, compact.taps, film.taps), ([8, 12], [0, 0], [16, 24]));
        let pair = Plan::new(false, false, false, false);
        assert_eq!((pair.count(), pair.reach(), pair.taps), (2, 74., [0, 0]));
        assert!(!pair.due(0, 0, true));
        assert_eq!([pair.casters(0), compact.casters(1), pair.pair()], [0., 0., 0.]);
        assert!(standard.pair() > 104. && standard.pair() < standard.casters(0));
        assert!(standard.casters(1) > 512. * 1.41 && compact.casters(0) > 192. * 1.41);
        assert_eq!(report(&standard, 30., 2048, 2048)["widthsM"], json!([30., 148., 384., 1024.]));
        assert_eq!(report(&compact, 30., 1024, 1024)["refreshFrames"], json!([1, 1, 3]));
    }
    #[test]
    fn distant_layers_take_turns_and_film_refreshes_every_frame() {
        let plan = Plan::new(false, false, true, true);
        let turns: Vec<(bool, bool)> = (0..8).map(|f| (plan.due(0, f, false), plan.due(1, f, false))).collect();
        assert_eq!(turns.iter().filter(|t| t.0).count(), 4);
        assert_eq!(turns.iter().filter(|t| t.1).count(), 2);
        assert!(turns.iter().all(|t| !(t.0 && t.1)), "two distant layers rendered in one frame");
        assert!(plan.due(0, 1, true) && plan.due(1, 1, true));
        let film = Plan::new(false, true, true, true);
        assert!((0..5).all(|f| film.due(0, f, false) && film.due(1, f, false)));
    }
    #[test]
    fn a_wide_view_holds_low_sun_casters_and_snaps_to_texels() {
        let sun = vec3(0.86, 0.34, 0.38).normalize();
        let width = Plan::width(1);
        let clip = matrix(vec3(40., 2., -15.), sun, width, 2048, reach(width));
        // A tower at the edge of the square, toward the sun and away from it.
        for point in [vec3(40. + 500., 60., -15.), vec3(40. - 500., 0., -15.), vec3(40., 0., -15. + 505.)] {
            let p = clip.project_point3(point);
            assert!(p.x.abs() <= 1. && p.y.abs() <= 1. && (0. ..=1.).contains(&p.z), "{point} leaves the view at {p}");
        }
        // Moving the focus by less than half a texel leaves the view in place.
        let texel = width / 2048.;
        let a = matrix(vec3(0., 0., 0.), sun, width, 2048, reach(width));
        let b = matrix(vec3(texel * 0.2, 0., texel * 0.2), sun, width, 2048, reach(width));
        let (pa, pb) = (a.project_point3(Vec3::ZERO), b.project_point3(Vec3::ZERO));
        assert!((pa.x - pb.x).abs() < 1e-6 && (pa.y - pb.y).abs() < 1e-6);
        // The detail cascade sits half its width along the view, or on a
        // nearer focus.
        assert_eq!(detail_center(Vec3::ZERO, vec3(0., 0., -10.)), vec3(0., 0., -4.));
        assert_eq!(detail_center(vec3(0., 1.2, 0.), Vec3::ZERO), Vec3::ZERO);
        assert_eq!(DETAIL_WIDTH / 2048., 0.00390625);
        // The near pair keeps its original matrix.
        assert_eq!(crate::lighting::shadow_matrix(vec3(3., 1., 2.), sun, 148., 2048), matrix(vec3(3., 1., 2.), sun, 148., 2048, 118.));
    }
}
