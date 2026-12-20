//! Bounded, deterministic acoustic edge diffraction around blocking colliders.
//! Extracts silhouette bypass points in the obstacle's oriented local frame
//! using tangent-ray intersections and Fermat edge projection, verifies the two
//! legs with physics rays, and evaluates Fresnel extra-path-length and bend-angle
//! attenuation + low-pass filtering with an apparent virtual source at the edge.
use super::*;
use crate::{Physics, Shape};
use glam::{Quat, vec3};

fn default_margin() -> f32 {
    0.2
}
fn default_max_detour() -> f32 {
    16.0
}
fn default_max_edges() -> u32 {
    4
}

/// `graphMix.spatial.occlusion.diffraction`.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Diffraction {
    /// Measure bent paths around blocking colliders when direct sight is
    /// occluded and no portal route connects source and listener.
    pub enabled: bool,
    /// Clearance offset in metres outside the blocking collider's silhouette.
    #[serde(default = "default_margin")]
    pub margin: f32,
    /// Maximum extra path length `(d1 + d2) - direct` in metres.
    #[serde(default = "default_max_detour")]
    pub max_detour: f32,
    /// Maximum candidate edges ray-verified per occluded voice per tick (1–8).
    #[serde(default = "default_max_edges")]
    pub max_edges: u32,
}
impl Default for Diffraction {
    fn default() -> Self {
        Self {
            enabled: false,
            margin: default_margin(),
            max_detour: default_max_detour(),
            max_edges: default_max_edges(),
        }
    }
}
impl Diffraction {
    pub(super) fn validate(&self) -> Result<()> {
        if !(0.02..=2.0).contains(&self.margin)
            || !(0.5..=100.0).contains(&self.max_detour)
            || !(1..=8).contains(&self.max_edges)
        {
            return Err(
                "graphMix.spatial.occlusion.diffraction accepts margin 0.02–2 m, maxDetour 0.5–100 m and maxEdges 1–8"
                    .into(),
            );
        }
        Ok(())
    }
}

/// Measured obstacle-edge diffraction path for one voice at one instant.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DiffractionPath {
    /// World coordinates of the diffracting edge (apparent virtual source).
    pub edge: [f32; 3],
    /// Total path length `|source - edge| + |edge - listener|` in metres.
    pub length: f32,
    /// Combined diffraction + residual leg transmission gain (0–1).
    pub gain: f32,
    /// Diffraction low-pass cutoff in Hz (20–20000).
    pub lowpass: f32,
}
impl DiffractionPath {
    pub(in crate::audio) fn validate(&self) -> Result<()> {
        if !self.edge.iter().all(|x| x.is_finite() && x.abs() <= 100_000.)
            || !(0.001..=200_000.).contains(&self.length)
            || !(0.0..=1.0).contains(&self.gain)
            || !(20.0..=OPEN).contains(&self.lowpass)
        {
            return Err(
                "invalid diffraction path (finite edge ±100000 m, positive length, gain 0–1, lowpass 20–20000 Hz)"
                    .into(),
            );
        }
        Ok(())
    }
    pub(super) fn lerp(self, other: Self, t: f32) -> Self {
        let a = Vec3::from(self.edge);
        let b = Vec3::from(other.edge);
        Self {
            edge: a.lerp(b, t).into(),
            length: self.length + (other.length - self.length) * t,
            gain: self.gain + (other.gain - self.gain) * t,
            lowpass: self.lowpass + (other.lowpass - self.lowpass) * t,
        }
    }
}

/// Local-space bounding center and half-extents of a physics collider shape.
fn local_bounds(shape: &Shape) -> Option<(Vec3, Vec3)> {
    match shape {
        Shape::Box { half_extents } => Some((Vec3::ZERO, Vec3::from(*half_extents))),
        Shape::Sphere { radius } => Some((Vec3::ZERO, Vec3::splat(*radius))),
        Shape::Capsule {
            radius,
            half_height,
        } => Some((Vec3::ZERO, vec3(*radius, *half_height + *radius, *radius))),
        Shape::Cylinder {
            radius,
            half_height,
            center,
            axis,
        }
        | Shape::Cone {
            radius,
            half_height,
            center,
            axis,
        } => {
            let u = Vec3::from(*axis).try_normalize().unwrap_or(Vec3::Y);
            let half = Vec3::from_array(std::array::from_fn(|a| {
                let ua = u[a].abs();
                ua * *half_height + (1.0 - ua * ua).max(0.0).sqrt() * *radius
            }));
            Some((Vec3::from(*center), half))
        }
        Shape::Convex { vertices, .. } | Shape::Mesh { vertices, .. } => {
            let first = Vec3::from(*vertices.first()?);
            let (mut lo, mut hi) = (first, first);
            for v in vertices.iter().take(4096) {
                let p = Vec3::from(*v);
                lo = lo.min(p);
                hi = hi.max(p);
            }
            Some(((lo + hi) * 0.5, ((hi - lo) * 0.5).max(Vec3::splat(0.01))))
        }
        Shape::Compound { parts } => {
            let mut acc: Option<(Vec3, Vec3)> = None;
            for part in parts {
                if let Some((c, h)) = local_bounds(part) {
                    let (lo, hi) = (c - h, c + h);
                    acc = Some(match acc {
                        None => (lo, hi),
                        Some((alo, ahi)) => (alo.min(lo), ahi.max(hi)),
                    });
                }
            }
            let (lo, hi) = acc?;
            Some(((lo + hi) * 0.5, ((hi - lo) * 0.5).max(Vec3::splat(0.01))))
        }
    }
}

/// 2D intersection of two rays `a -> ca` and `b -> cb` when both travel past
/// opposite corners of a finite-thickness obstacle face.
fn intersect_2d(a: [f32; 2], ca: [f32; 2], b: [f32; 2], cb: [f32; 2]) -> Option<[f32; 2]> {
    let da = [ca[0] - a[0], ca[1] - a[1]];
    let db = [cb[0] - b[0], cb[1] - b[1]];
    let denom = da[0] * db[1] - da[1] * db[0];
    if denom.abs() < 1e-6 {
        return None;
    }
    let rhs = [b[0] - a[0], b[1] - a[1]];
    let ta = (rhs[0] * db[1] - rhs[1] * db[0]) / denom;
    let tb = (rhs[0] * da[1] - rhs[1] * da[0]) / denom;
    // The apex must lie forward along both grazing rays (past the corners).
    if ta < 1.0 - 1e-3 || tb < 1.0 - 1e-3 || ta > 8.0 || tb > 8.0 {
        return None;
    }
    Some([a[0] + da[0] * ta, a[1] + da[1] * ta])
}

/// Deterministic candidate diffraction edge points around `body_id`, sorted by
/// increasing detour length `(d1 + d2) - direct`.
pub(super) fn candidates(
    listener: Vec3,
    source: Vec3,
    body_id: &str,
    physics: &Physics,
    cfg: &Diffraction,
) -> Vec<(Vec3, f32)> {
    let (Some(body), Some(pose)) = (physics.body(body_id), physics.pose(body_id)) else {
        return vec![];
    };
    let Some((local_center, half)) = local_bounds(&body.shape) else {
        return vec![];
    };
    let pos = Vec3::from(pose.translation);
    let rot = Quat::from_array(pose.rotation).normalize();
    let inv = rot.conjugate();
    let l_loc = inv * (listener - pos) - local_center;
    let s_loc = inv * (source - pos) - local_center;
    let direct = (source - listener).length();
    if direct < 1e-3 {
        return vec![];
    }

    let margin = cfg.margin;
    let pad = half + Vec3::splat(margin);
    let mut raw: Vec<Vec3> = Vec::with_capacity(18);

    // 1. Six cardinal silhouette bypasses (±X, ±Y, ±Z) using exact 2D tangent-ray
    //    intersections to clear finite-thickness walls and Fermat projection on the
    //    remaining edge axis.
    for a in 0..3usize {
        let b = (a + 1) % 3;
        let c = (a + 2) % 3;
        // Pick the transverse axis across which source and listener span the obstacle.
        let (trans, along) = if (s_loc[b] * l_loc[b] < 0.0)
            && (s_loc[b] - l_loc[b]).abs() >= (s_loc[c] - l_loc[c]).abs()
        {
            (b, c)
        } else if s_loc[c] * l_loc[c] < 0.0 {
            (c, b)
        } else if (s_loc[b] - l_loc[b]).abs() >= (s_loc[c] - l_loc[c]).abs() {
            (b, c)
        } else {
            (c, b)
        };
        for sign_a in [-1.0f32, 1.0] {
            let corner_a = sign_a * (half[a] + margin * 0.5);
            let s_side = if s_loc[trans] >= 0.0 { 1.0 } else { -1.0 };
            let l_side = if l_loc[trans] >= 0.0 { 1.0 } else { -1.0 };
            let (p_trans, p_a) = if s_side != l_side
                && s_loc[trans].abs() > half[trans]
                && l_loc[trans].abs() > half[trans]
            {
                let cs = [s_side * (half[trans] + margin * 0.35), corner_a];
                let cl = [l_side * (half[trans] + margin * 0.35), corner_a];
                if let Some([pt, pa]) = intersect_2d(
                    [s_loc[trans], s_loc[a]],
                    cs,
                    [l_loc[trans], l_loc[a]],
                    cl,
                ) {
                    (pt, pa + sign_a * (margin * 0.5))
                } else {
                    (0.5 * (s_loc[trans] + l_loc[trans]).clamp(-pad[trans], pad[trans]), sign_a * pad[a])
                }
            } else {
                // Same-side or grazing bypass: hug the nearer corner pushed out by margin.
                let near_side = if s_loc[trans].abs() < l_loc[trans].abs() {
                    s_side
                } else {
                    l_side
                };
                (near_side * pad[trans], sign_a * pad[a])
            };
            // Optimal Fermat coordinate along the remaining axis `along`.
            let rs = ((s_loc[trans] - p_trans).powi(2) + (s_loc[a] - p_a).powi(2)).sqrt();
            let rl = ((l_loc[trans] - p_trans).powi(2) + (l_loc[a] - p_a).powi(2)).sqrt();
            let p_along = if rs + rl > 1e-5 {
                (s_loc[along] * rl + l_loc[along] * rs) / (rs + rl)
            } else {
                0.5 * (s_loc[along] + l_loc[along])
            }
            .clamp(-pad[along], pad[along]);

            let mut p = Vec3::ZERO;
            p[a] = p_a;
            p[trans] = p_trans;
            p[along] = p_along;
            raw.push(p);
        }
    }

    // 2. Twelve OBB edge Fermat projections pushed outward by `margin` on both
    //    normal axes (handles L-corners and rotated obstacles cleanly).
    for k in 0..3usize {
        let i = (k + 1) % 3;
        let j = (k + 2) % 3;
        for si in [-1.0f32, 1.0] {
            for sj in [-1.0f32, 1.0] {
                let ci = si * pad[i];
                let cj = sj * pad[j];
                let rs = ((s_loc[i] - ci).powi(2) + (s_loc[j] - cj).powi(2)).sqrt();
                let rl = ((l_loc[i] - ci).powi(2) + (l_loc[j] - cj).powi(2)).sqrt();
                let tk = if rs + rl > 1e-5 {
                    (s_loc[k] * rl + l_loc[k] * rs) / (rs + rl)
                } else {
                    0.5 * (s_loc[k] + l_loc[k])
                }
                .clamp(-pad[k], pad[k]);
                let mut p = Vec3::ZERO;
                p[i] = ci;
                p[j] = cj;
                p[k] = tk;
                raw.push(p);
            }
        }
    }

    // Transform back to world space, filter by detour, deduplicate and sort deterministically.
    let mut scored: Vec<(Vec3, f32, f32)> = Vec::new();
    for p_loc in raw {
        let world = pos + rot * (p_loc + local_center);
        if !world.is_finite() {
            continue;
        }
        let length = (source - world).length() + (world - listener).length();
        let detour = length - direct;
        if !(1e-4..=cfg.max_detour).contains(&detour) {
            continue;
        }
        if scored.iter().any(|(prev, _, _)| prev.distance_squared(world) < 0.02) {
            continue;
        }
        scored.push((world, length, detour));
    }
    scored.sort_by(|a, b| {
        a.2.total_cmp(&b.2)
            .then_with(|| a.0.x.total_cmp(&b.0.x))
            .then_with(|| a.0.y.total_cmp(&b.0.y))
            .then_with(|| a.0.z.total_cmp(&b.0.z))
    });
    scored.truncate(cfg.max_edges as usize);
    scored.into_iter().map(|(p, len, _)| (p, len)).collect()
}

/// Physical Fresnel/UTD-inspired diffraction gain and low-pass cutoff from
/// extra path length (`detour`, metres), bend directions (`dir_in` toward edge,
/// `dir_out` from edge to listener), and ray-measured leg obstruction.
pub(super) fn evaluate(
    detour: f32,
    dir_in: Vec3,
    dir_out: Vec3,
    legs: Obstruction,
) -> (f32, f32) {
    let extra = detour.max(0.0);
    let bend = (1.0 - dir_in.dot(dir_out)).clamp(0.0, 2.0);
    // Low frequencies diffract efficiently around corners; higher frequencies
    // drop off sharply with both extra path length (sqrt Fresnel) and bend angle.
    let diff_gain = (1.0 / (1.0 + 0.85 * extra.sqrt() + 0.35 * bend)).clamp(0.0, 1.0);
    let diff_hz = (OPEN / (1.0 + 10.0 * extra + 18.0 * bend * bend)).clamp(180.0, OPEN);
    (diff_gain * legs.transmission, air::series(diff_hz, legs.lowpass))
}
