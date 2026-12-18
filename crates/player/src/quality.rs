//! Lighting detail by graphics profile. A draw may switch one feature off
//! to measure it against an otherwise identical frame. Nothing here reads
//! the scene, so the same request always resolves to the same settings.
use serde::Deserialize;
use serde_json::{Value, json};

pub const AMBIENT_OCCLUSION: u32 = 1;
pub const LIGHT_CLUSTERS: u32 = 2;

/// Optional `shading` member of a draw request. An omitted field keeps the
/// profile default. A feature the profile lacks cannot be forced on.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Overrides {
    pub ambient_occlusion: Option<bool>,
    pub light_clusters: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quality {
    pub features: u32,
    /// World radius in metres, strength, slices, steps per side.
    pub occlusion: [f32; 4],
    /// Fade start and end in metres, largest footprint in internal pixels.
    pub occlusion_range: [f32; 4],
}
impl Quality {
    /// `height` is the internal render height. Offline frames have no
    /// temporal resolve to integrate slices, so they trace more of them.
    pub fn new(compact: bool, offline: bool, request: &Overrides, height: f32) -> Self {
        let mut features = 0;
        if request.ambient_occlusion.unwrap_or(true) {
            features |= AMBIENT_OCCLUSION;
        }
        if request.light_clusters.unwrap_or(true) {
            features |= LIGHT_CLUSTERS;
        }
        let (slices, steps, reach) = if offline {
            (6., 6., 0.2)
        } else if compact {
            (2., 3., 0.12)
        } else {
            (3., 4., 0.18)
        };
        let radius = if features & AMBIENT_OCCLUSION != 0 { 1.1 } else { 0. };
        Self {
            features,
            occlusion: [radius, 1., slices, steps],
            occlusion_range: [80., 112., (reach * height).max(8.), 0.],
        }
    }
    pub fn has(&self, feature: u32) -> bool {
        self.features & feature != 0
    }
    /// Depth taps traced per half-resolution texel.
    pub fn occlusion_taps(&self) -> u32 {
        if self.has(AMBIENT_OCCLUSION) {
            (self.occlusion[2] * self.occlusion[3]) as u32 * 2
        } else {
            0
        }
    }
    pub fn report(&self) -> Value {
        json!({"ambientOcclusion":{"enabled":self.has(AMBIENT_OCCLUSION),"method":"horizon",
            "radiusM":self.occlusion[0],"strength":self.occlusion[1],"slices":self.occlusion[2],
            "stepsPerSide":self.occlusion[3],"depthTaps":self.occlusion_taps(),
            "fadeM":[self.occlusion_range[0],self.occlusion_range[1]],"maxFootprintPx":self.occlusion_range[2],
            "resolution":"half","appliesTo":"ambient share of each opaque pixel"}})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_order_occlusion_cost_and_overrides_only_remove_work() {
        let none = Overrides::default();
        let standard = Quality::new(false, false, &none, 720.);
        let compact = Quality::new(true, false, &none, 480.);
        let film = Quality::new(false, true, &none, 1080.);
        assert!(standard.has(AMBIENT_OCCLUSION) && compact.has(AMBIENT_OCCLUSION));
        assert_eq!(
            (compact.occlusion_taps(), standard.occlusion_taps(), film.occlusion_taps()),
            (12, 24, 72)
        );
        assert!(compact.occlusion_range[2] < standard.occlusion_range[2]);
        let off: Overrides = serde_json::from_value(json!({"ambientOcclusion":false})).unwrap();
        let q = Quality::new(false, false, &off, 720.);
        assert_eq!((q.features, q.occlusion[0], q.occlusion_taps()), (LIGHT_CLUSTERS, 0., 0));
        assert_eq!(q.report()["ambientOcclusion"]["enabled"], false);
        assert!(serde_json::from_value::<Overrides>(json!({"occlusion":1})).is_err());
        let fixed: Overrides = serde_json::from_value(json!({"lightClusters":false})).unwrap();
        let q = Quality::new(false, false, &fixed, 720.);
        assert!(q.has(AMBIENT_OCCLUSION) && !q.has(LIGHT_CLUSTERS));
    }
}
