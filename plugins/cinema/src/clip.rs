//! Film-only camera depth planes. Keep legacy projection, focus defaults,
//! receipts and pass schedules untouched when no clip track is authored.
use super::*;
use timeline::Shot;

pub(super) const TRACKS: [&str; 2] = ["nearMeters", "farMeters"];
pub(super) fn authored(s: &Shot) -> bool {
    TRACKS.iter().any(|key| s.tracks.contains_key(*key))
}

#[derive(Clone, Copy)]
pub(super) struct Planes {
    pub near: f64,
    pub far: f64,
    pub enabled: bool,
}
impl Default for Planes {
    fn default() -> Self {
        Self {
            near: 0.07,
            far: 490.,
            enabled: false,
        }
    }
}
impl Planes {
    fn checked(near: f64, far: f64) -> Result<Self> {
        ensure!(
            near.is_finite()
                && far.is_finite()
                && near >= 0.01
                && far <= 1e7
                && far >= near * 1.0001,
            "nearMeters and farMeters require 0.01 <= near < far <= 10000000 and a separation of at least 0.01% of near"
        );
        // Reverse-Z floating-point depth preserves precision across planetary
        // horizons up to 1e9:1 (matching world::schema::validate_clip_planes).
        ensure!(
            far <= 1e9 * near,
            "farMeters / nearMeters exceeds 1000000000. Increase the near plane or shorten the shot's depth range"
        );
        Ok(Self {
            near,
            far,
            enabled: true,
        })
    }
    pub fn sample(s: &Shot, frame: f64) -> Result<Self> {
        let base = Self::default();
        if !authored(s) {
            return Ok(base);
        }
        Self::checked(
            s.number("nearMeters", frame, base.near),
            s.number("farMeters", frame, base.far),
        )
    }
    pub fn minimum_focus(self) -> f64 {
        self.near.min(0.07)
    }
    pub fn describe(self, row: &mut Value, focus: f64) {
        if self.enabled {
            row["nearMeters"] = json!(self.near);
            row["farMeters"] = json!(self.far);
            row["focusOutsideClip"] = json!(focus < self.near || focus > self.far);
        }
    }
    pub fn wire(self, row: &mut Value) {
        if self.enabled {
            row["filmClip"] = json!([self.near, self.far]);
        }
    }
}

/// Project the part of a subject's oriented box between the two planes.
/// Box3::points encodes corner neighbors by flipping a single axis bit.
/// Testing the eight corners alone misses a slab through the entire box.
pub(super) fn depth_bounds(
    view: &framing::View,
    corners: &[glam::DVec3; 8],
) -> Option<(glam::DVec2, glam::DVec2)> {
    use glam::DVec2;
    let mut lo = DVec2::splat(f64::INFINITY);
    let mut hi = DVec2::splat(f64::NEG_INFINITY);
    let mut include = |v| {
        let xy = view.project(v);
        lo = lo.min(xy);
        hi = hi.max(xy);
    };
    let Planes { near, far, .. } = view.planes;
    for (i, &a) in corners.iter().enumerate() {
        if (near..=far).contains(&a.z) {
            include(a);
        }
        for bit in [1, 2, 4] {
            if i & bit != 0 {
                continue;
            }
            let b = corners[i | bit];
            for z in [near, far] {
                if a.z.min(b.z) < z && z < a.z.max(b.z) {
                    include(a.lerp(b, (z - a.z) / (b.z - a.z)));
                }
            }
        }
    }
    lo.is_finite().then_some((lo, hi))
}

/// Transfer shortcuts into the ordinary track table. Never overwrite a
/// keyframed value silently when an inline camera repeats the same plane.
pub(super) fn transfer(input: &Value, tracks: &mut Value) -> Result<()> {
    for k in TRACKS {
        if let Some(value) = input.get(k) {
            ensure!(tracks.get(k).is_none(), "{k} specified more than once");
            ensure!(
                value.is_number(),
                "use a number for {k} or supply a keyed value inside tracks"
            );
            tracks[k] = value.clone();
        }
    }
    Ok(())
}

pub(super) fn schema(shot: &mut Value, direct: Option<&mut Value>) {
    let mut direct = direct;
    for k in TRACKS {
        let description = if k == "nearMeters" {
            "Near clip distance along the view axis, in metres. Default 0.07. Minimum 0.01, positive separation and far/near <= 1000000000."
        } else {
            "Far clip distance along the view axis, in metres. Default 490. Maximum 10000000, at least 1.0001 times near."
        };
        let scalar =
            json!({"type":"number","minimum":0.01,"maximum":10_000_000,"description":description});
        if let Some(props) = direct.as_mut() {
            props[k] = scalar.clone();
            shot["properties"][k] = scalar.clone();
        }
        shot["properties"]["tracks"]["properties"][k] = json!({
            "description":description,"oneOf":[scalar,{"type":"object","description":"A scalar keyframe track, evaluated separately at each shutter phase."}]});
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finite_well_separated_planes_support_macro_and_distance() {
        for (n, f) in [
            (0.01, 0.05),
            (0.01, 1000.),
            (0.01, 1000.1),
            (0.01, 1e7),
            (1., 10000.),
            (1., 1e7),
            (0.07, 490.),
        ] {
            let p = Planes::checked(n, f).unwrap();
            assert!(p.near as f32 > 0. && (p.near as f32) < p.far as f32);
            assert_eq!(p.minimum_focus(), n.min(0.07));
        }
        for (n, f) in [
            (0.009, 10.),
            (3., 3.00001),
            (3., 2.),
            (1., 10_000_001.),
            (f64::NAN, 1.),
            (1., f64::INFINITY),
        ] {
            assert!(Planes::checked(n, f).is_err());
        }
    }
}
