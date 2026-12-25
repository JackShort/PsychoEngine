//! Material streaming hints from presented poses. Bounds are conservative and
//! do not account for occlusion. No readback, depth dependency or simulation state.
use super::{Bounds, Mat4, Vec3, material::MAX_LAYERS};
use serde_json::{Value, json};

/// The view that sees a piece.
#[derive(Clone, Copy)]
pub(super) struct Aim {
    clip: Mat4,
    extent: [Vec3; 3],
}
/// A material layer that a piece shows on so much of the screen.
#[derive(Clone, Copy)]
pub(super) struct Ask {
    slot: u32,
    area: f32,
    translucent: bool,
}
impl Aim {
    pub(super) fn new(clip: Mat4) -> Self {
        Self { clip, extent: [0, 1, 3].map(|i| clip.row(i).truncate().abs()) }
    }
    /// Project an interval using both ends of the clip-space W interval.
    /// When the box crosses the eye plane, keep the conservative screen edge.
    fn span(center: f32, radius: f32, near: f32, far: f32) -> f32 {
        let lo = center - radius;
        let hi = center + radius;
        let a = lo / if lo < 0. { near } else { far };
        let b = hi / if hi > 0. { near } else { far };
        (b.min(1.) - a.max(-1.)).max(0.) * 0.5
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn ask(
        &self,
        asks: &mut Vec<Ask>,
        bounds: Bounds,
        travel: f32,
        opacity: f32,
        color: Option<u32>,
        emission: Option<u32>,
        translucent: bool,
    ) {
        if (color.is_none() && emission.is_none()) || opacity <= 0. {
            return;
        }
        let h = (bounds.hi - bounds.lo) * 0.5 + Vec3::splat(travel);
        let v = self.clip * bounds.center().extend(1.);
        let depth = self.extent[2].dot(h);
        let far = v.w + depth;
        if far <= 0.00001 {
            return;
        }
        let near = (v.w - depth).max(0.00001);
        let x = Self::span(v.x, self.extent[0].dot(h), near, far);
        let y = Self::span(v.y, self.extent[1].dot(h), near, far);
        let area = x * y * opacity.min(1.);
        if !area.is_finite() || area <= 0. {
            return;
        }
        for slot in [color, emission.filter(|id| color != Some(*id))]
            .into_iter()
            .flatten()
        {
            // Material slots have already passed manifest validation. Skip
            // the unbound sentinel if a layer has no authored map.
            if (slot as usize) < MAX_LAYERS {
                asks.push(Ask { slot, area, translucent });
            }
        }
    }
}
pub(super) struct Demand {
    pub(super) scores: Vec<f32>,
    pub(super) translucent_scores: Vec<f32>,
    pieces: Vec<u32>,
}

impl Default for Demand {
    fn default() -> Self {
        Self {
            scores: vec![0.; MAX_LAYERS],
            translucent_scores: vec![0.; MAX_LAYERS],
            pieces: vec![0; MAX_LAYERS],
        }
    }
}

impl Demand {
    pub(super) fn begin(&mut self) {
        self.scores.fill(0.);
        self.translucent_scores.fill(0.);
        self.pieces.fill(0);
    }
    /// Count what the pieces of a frame ask for.
    pub(super) fn settle(&mut self, asks: &[Ask]) {
        for &Ask { slot, area, translucent } in asks {
            let i = slot as usize;
            self.scores[i] = (self.scores[i] + area).min(1.);
            if translucent {
                self.translucent_scores[i] = (self.translucent_scores[i] + area).min(1.);
            }
            self.pieces[i] += 1;
        }
    }

    pub(super) fn report(&self) -> Value {
        let mut layers: Vec<_> = (0..MAX_LAYERS).filter(|i| self.pieces[*i] != 0).collect();
        layers.sort_by(|a, b| self.scores[*b].total_cmp(&self.scores[*a]));
        Value::Array(
            layers
                .into_iter()
                .map(|i| {
                    json!({
                        "slot":i, "boundsCoverage":self.scores[i], "pieces":self.pieces[i]
                    })
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    impl Demand {
        #[allow(clippy::too_many_arguments)]
        fn include(&mut self, aim: Aim, bounds: Bounds, travel: f32, opacity: f32, color: Option<u32>, emission: Option<u32>, translucent: bool) {
            let mut asks = vec![];
            aim.ask(&mut asks, bounds, travel, opacity, color, emission, translucent);
            self.settle(&asks);
        }
    }
    fn box_at(x: f32, z: f32, width: f32) -> Bounds {
        let p = Vec3::new(x, 0., z);
        let h = Vec3::splat(width * 0.5);
        Bounds {
            lo: p - h,
            hi: p + h,
        }
    }

    #[test]
    fn projection_is_pose_and_slot_based_and_resets_on_cuts() {
        let mut scores = Demand::default();
        let clip = Mat4::perspective_rh(std::f32::consts::FRAC_PI_2, 1., 0.1, 100.);
        scores.begin();
        let aim = Aim::new(clip);
        scores.include(aim, box_at(0., -3., 2.), 0., 1., Some(500), Some(3), false);
        scores.include(aim, box_at(0., -9., 2.), 0., 1., Some(14), Some(14), true);
        scores.include(aim, box_at(0., 4., 2.), 0., 1., Some(1), None, false);
        scores.include(aim, box_at(28., -9., 2.), 0., 1., Some(2), None, false);
        assert!((scores.scores[500] - 0.25).abs() < 1e-5);
        assert_eq!(scores.scores[500], scores.scores[3]);
        assert_eq!(scores.translucent_scores[500], 0.);
        assert!((scores.scores[14] - 1. / 64.).abs() < 1e-5);
        assert_eq!(scores.translucent_scores[14], scores.scores[14]);
        assert_eq!(scores.pieces[14], 1);
        assert_eq!(scores.report().as_array().unwrap().len(), 3);
        assert_eq!(scores.report()[2]["slot"], 14);
        scores.begin();
        assert_eq!(scores.report(), json!([]));
        assert_eq!(scores.scores[500], 0.);
        assert_eq!(scores.translucent_scores[14], 0.);
    }

    #[test]
    fn clip_edges_deformation_and_instance_accumulation_are_bounded() {
        let mut scores = Demand::default();
        scores.begin();
        let aim = Aim::new(Mat4::IDENTITY);
        scores.include(aim, box_at(1., 0., 1.), 0., 1., Some(5), None, false);
        assert_eq!(scores.scores[5], 0.125);
        scores.include(aim, box_at(1.75, 0., 1.), 0.5, 1., None, Some(5), false);
        assert_eq!(scores.scores[5], 0.25);
        for _ in 0..16 {
            scores.include(aim, box_at(0., 0., 2.), 0., 0.25, Some(5), None, true);
        }
        assert_eq!(scores.scores[5], 1.);
        assert_eq!(scores.translucent_scores[5], 1.);
        scores.begin();
        let aim = Aim::new(Mat4::perspective_rh(1., 1., 0.1, 100.));
        scores.include(aim, box_at(0., 0., 4.), 0., 1., Some(6), None, false);
        assert_eq!(scores.scores[6], 1.);
    }
}
